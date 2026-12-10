"use strict";

const localeNames = UNIZIP_CATALOG.languages;
const catalogs = UNIZIP_CATALOG.strings;
const LANGUAGE_KEY = "unizip-interface-language";

function supportedLocale(tag) {
  try {
    const locale = new Intl.Locale(tag.replaceAll("_", "-"));
    if (locale.language === "zh") {
      const traditional = locale.script === "Hant" ||
        (!locale.script && ["TW", "HK", "MO"].includes(locale.region));
      return traditional ? "zh-TW" : "zh-CN";
    }
    return Object.hasOwn(localeNames, locale.language) ? locale.language : null;
  } catch {
    return null;
  }
}

function readLanguagePreference() {
  try {
    if (!window.__TAURI__) return localStorage.getItem(LANGUAGE_KEY) || "system";
    const pending = sessionStorage.getItem(LANGUAGE_KEY);
    if (pending) return pending;
  } catch { /* storage is optional */ }
  return window.__UNIZIP_INTERFACE_LANGUAGE__ ?? "system";
}

const languagePreference = readLanguagePreference();
const unizipLocale = (languagePreference !== "system" && supportedLocale(languagePreference)) ||
  (window.__UNIZIP_SYSTEM_LANGUAGE__ && supportedLocale(window.__UNIZIP_SYSTEM_LANGUAGE__)) ||
  navigator.languages.map(supportedLocale).find(Boolean) || "en";

function lookupTranslation(source) {
  if (unizipLocale === "zh-CN") return source;
  const catalog = catalogs[unizipLocale];
  if (catalog && Object.hasOwn(catalog, source)) return catalog[source];
  return Object.hasOwn(catalogs.en, source) ? catalogs.en[source] : undefined;
}

function interpolateTranslation(template, values) {
  return template.replace(/\{([a-zA-Z_][a-zA-Z_0-9]*|\d+)\}/g, (token, id) =>
    Object.hasOwn(values, id) ? String(values[id]) : token);
}

function t(source, ...values) {
  const template = lookupTranslation(source) ?? source;
  return values.length ? interpolateTranslation(template, values) : template;
}

let nativeMessagePatterns;

function translateNative(source) {
  if (unizipLocale === "zh-CN") return source;
  const literal = lookupTranslation(source);
  if (literal !== undefined) return literal;
  // Match only the format strings UniZip emits. Use literal separators so
  // archive-controlled names are never treated as patterns or new templates.
  nativeMessagePatterns ??= UNIZIP_CATALOG.patterns.map(template => ({
    translated: lookupTranslation(template),
    parts: template.split(/\{([a-zA-Z_][a-zA-Z_0-9]*|\d+)\}/g),
  })).filter(({ translated, parts }) => translated !== undefined &&
    parts.length > 1 && parts.slice(2, -1).every((part, index) => index % 2 || part));
  for (const { translated, parts } of nativeMessagePatterns) {
    const [prefix] = parts;
    const suffix = parts.at(-1);
    if (!source.startsWith(prefix) || !source.endsWith(suffix)) continue;
    const end = source.length - suffix.length;
    let cursor = prefix.length;
    const values = Object.create(null);
    for (let index = 1; index < parts.length - 1; index += 2) {
      const boundary = index === parts.length - 2 ? end : source.indexOf(parts[index + 1], cursor);
      if (boundary < cursor || boundary > end) break;
      values[parts[index]] = source.slice(cursor, boundary);
      if (index === parts.length - 2) return interpolateTranslation(translated, values);
      cursor = boundary + parts[index + 1].length;
    }
  }
  return source;
}

function localizeDocument() {
  document.documentElement.lang = unizipLocale;
  document.documentElement.dir = unizipLocale === "ar" ? "rtl" : "ltr";
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
    acceptNode: node => node.parentElement.closest("script, style") ?
      NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
  });
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const source = node.nodeValue.trim();
    if (source) {
      const translation = lookupTranslation(source);
      if (translation !== undefined && translation !== source) {
        const start = node.nodeValue.indexOf(source);
        node.nodeValue = node.nodeValue.slice(0, start) + translation + node.nodeValue.slice(start + source.length);
      }
    }
  }
  for (const node of document.querySelectorAll("[aria-label], [title], [placeholder], [alt]")) {
    for (const field of ["aria-label", "title", "placeholder", "alt"]) {
      if (node.hasAttribute(field)) node.setAttribute(field, t(node.getAttribute(field)));
    }
  }
  const control = document.getElementById("language");
  for (const [locale, name] of Object.entries(localeNames)) {
    const option = new Option(name, locale);
    option.lang = locale;
    option.dir = "auto";
    control.add(option);
  }
  if (languagePreference === "system" || Object.hasOwn(localeNames, languagePreference)) {
    control.value = languagePreference;
  }
}

localizeDocument();
