import assert from "node:assert/strict";
import { access, readFile } from "node:fs/promises";
import vm from "node:vm";

const read = path => readFile(new URL(path, import.meta.url), "utf8");
const catalogScript = await read("../ui/locales/catalog.js");
const runtimeScript = await read("../ui/i18n.js");
const installer = await read("../src/shell_integration/windows.rs");
const installerStrings = [...installer.matchAll(/^const INSTALL_(?:TITLE|QUESTION|FAILED): &str = ("(?:[^"\\]|\\.)*");$/gm)]
  .map(match => JSON.parse(match[1]));
assert.equal(installerStrings.length, 3);
const finderActions = [
  "用 UniZip 解压到当前文件夹",
  "用 UniZip 解压到…",
  "用 UniZip 打开",
  "用 UniZip 压缩",
  "用 UniZip 解压",
];
const placeholder = /\{([a-zA-Z_][a-zA-Z_0-9]*|\d+)\}/g;
const argumentsFor = value => Array.from(value.matchAll(placeholder), match => match[1]).sort();

function open(language, languages) {
  const select = { value: "system", add() {} };
  const context = vm.createContext({
    window: {},
    navigator: { languages },
    localStorage: { getItem: () => language },
    document: {
      documentElement: {},
      body: {},
      createTreeWalker: () => ({ nextNode: () => null }),
      querySelectorAll: () => [],
      getElementById: () => select,
    },
    NodeFilter: { SHOW_TEXT: 4 },
    Option: function () {},
  });
  vm.runInContext(catalogScript, context);
  vm.runInContext(runtimeScript, context);
  return expression => vm.runInContext(expression, context);
}

const english = open("system", ["en-GB"]);
const { languages, strings, patterns } = english("UNIZIP_CATALOG");
const readme = await read("../README.md");
for (const code of Object.keys(languages)) {
  const app = open(code, ["en"]);
  assert.equal(app("document.documentElement.lang"), code);
  assert.equal(app("document.documentElement.dir"), code === "ar" ? "rtl" : "ltr");
  if (code !== "en") {
    const file = `docs/readme/README.${code}.md`;
    assert.ok(readme.includes(`(${file})`), `README link for ${code}`);
    await access(new URL(`../${file}`, import.meta.url));
  }
  for (const key of ["内嵌归档.zip", "-修改.zip", "-注释.zip"]) {
    const name = app(`t(${JSON.stringify(key)})`);
    assert.match(name, /^[^<>:"/\\|?*]+\.zip$/u, `${code}: ${key}`);
  }
  if (code === "zh-CN") continue;
  assert.ok(Object.keys(strings[code]).length > 850, `Catalog coverage for ${code}`);
  for (const source of [...installerStrings, ...finderActions]) {
    assert.ok(Object.hasOwn(strings[code], source), `Missing shell localization for ${code}: ${source}`);
  }
  for (const [source, text] of Object.entries(strings[code])) {
    assert.deepEqual(argumentsFor(text), argumentsFor(source), `${code}: ${source}`);
  }
}
for (const pattern of patterns) assert.ok(strings.en[pattern], pattern);

assert.equal(open("system", ["zh-HK", "en"])("unizipLocale"), "zh-TW");
assert.equal(open("system", ["zh-Hans-TW", "en"])("unizipLocale"), "zh-CN");
assert.equal(open("system", ["sv", "pt-BR"])("unizipLocale"), "pt");
assert.equal(open("system", ["sv"])("unizipLocale"), "en");
assert.equal(open("bogus", ["ja-JP"])("unizipLocale"), "ja");
assert.equal(english('t("未登录测试")'), "未登录测试");
assert.equal(english('t("{0}-解压", "資料{1}.zip")'), "資料{1}.zip-extracted");
assert.equal(
  english('translateNative("名称“資料{reason}.zip”无法使用。详细信息。")'),
  "The name “資料{reason}.zip” cannot be used. 详细信息。",
);
assert.equal(open("de", ["en"])('t("解压到当前文件夹")'), "Hier entpacken");
assert.equal(open("ja", ["en"])('t("解压到当前文件夹")'), "ここに展開");
console.log(`Verified ${Object.keys(languages).length} locales, README links, placeholders, and language fallback.`);
