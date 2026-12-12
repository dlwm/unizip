"use strict";

const releases = [
  {
    version: "1.3.2",
    date: "2026-12-12",
    changes: [
      t("修复带分卷标记的单文件 ZIP 无法打开的问题，并在缺卷时提示需要补齐的文件。"),
      t("右键解压可输入密码、尝试整个密码字典或选用一条。同批归档可复用已验证的密码。"),
    ],
  },
  {
    version: "1.3.1",
    date: "2026-12-11",
    changes: [
      t("优化 Windows 任务栏图标。主窗口、压缩小窗和原生解压小窗在显示前载入 UniZip 图标。"),
      t("解压浮层把保存位置、输出方式和同名处理放在一起。解压范围等二选一设置改用勾选框。"),
      t("向可编辑 ZIP 拖入文件时，明确区分打开压缩包和添加到当前 ZIP。"),
    ],
  },
  {
    version: "1.3.0",
    date: "2026-12-11",
    changes: [
      t("应用界面和 README 支持 19 种语言。默认跟随系统，也可在设置中手动切换。"),
      t("Windows 安装提示和 macOS 访达快速操作跟随系统显示语言。升级时保留已有的右键菜单选择。"),
    ],
  },
  {
    version: "1.2.2",
    date: "2026-12-09",
    changes: [
      t("双击归档内的普通文件可用系统默认应用打开，无需先手动解压。打开可执行文件和脚本前会确认。"),
      t("压缩和向 ZIP 添加文件时自动跳过符号链接及特殊文件。"),
    ],
  },
  {
    version: "1.2.1",
    date: "2026-12-09",
    changes: [
      t("右键解压会显示分卷数，并用归档名称创建目标文件夹，例如 BAW2.part1.rar 解压到 BAW2。"),
      t("Windows 解压小窗新增进度百分比、速度和预计剩余时间，来源与目标路径可展开查看。"),
      t("Windows 解压小窗为任务栏提供 UniZip 图标。"),
    ],
  },
  {
    version: "1.2.0",
    date: "2026-12-09",
    changes: [
      t("ZIP、7z 和 RAR 常见分卷支持从续卷打开，批量选择同组文件只解压一次。Windows 11 右键菜单可识别编号分卷。"),
      t("「源码交付」压缩预设会跳过 .git、node_modules 和 target 子目录。"),
      t("解压到已有目录可保留两份同名文件，批量任务可按当前筛选重试或移除。"),
      t("Windows 可更换拖出文件的暂存目录，空间不足时可直接改用「解压到…」。"),
      t("修复手选文件名编码后部分加密 RAR 无法打开的问题，缺分卷时提示具体文件名。"),
    ],
  },
  {
    version: "1.1.0",
    date: "2026-12-03",
    changes: [
      t("Windows 11 可右键选择「UniZip → 压缩到…」，把多个文件和文件夹加入同一个压缩包。一级菜单提供 UniZip 图标。"),
      t("文件列表支持框选和键盘连续选择。抓住选中的文件名，可将整组选区拖到访达或 Windows 资源管理器。"),
      t("把外部文件拖到可编辑 ZIP 的文件列表，可添加到当前包内目录并另存副本。macOS 的访达「打开方式」新增归档格式声明。"),
      t("Windows 菜单扩展使用新的测试证书，旧版用户可从设置中的右键菜单打开随包公钥证书。"),
    ],
  },
  {
    version: "1.0.0",
    date: "2026-11-30",
    changes: [
      t("Finder 右键压缩打开独立双栏小窗。压缩时窗口缩小，显示 macOS 原生进度条，完成后可打开归档或显示保存位置。"),
      t("Windows 11 一级右键菜单支持打开归档、解压到当前文件夹和选择解压位置。当前文件夹解压会为每个归档创建同名目录，遇到同名自动编号。"),
      t("Windows 新增 27 种压缩格式图标，并提供直达系统默认应用设置的入口。"),
      t("文件名错误会指出具体名称和原因。文件名里已有的 Unicode 替换字符可以原样压缩和解压。"),
    ],
  },
  {
    version: "0.30.0",
    date: "2026-11-27",
    changes: [
      t("可以把 ZIP 或 ZIP64 附加到载体文件并另存副本。UniZip 可按内容识别和浏览内嵌归档。"),
      t("解压时检查目标磁盘余量。普通 ZIP 会核对目录和数据边界，源归档或分卷变化时提示重新打开。"),
      t("长文件名保留真实扩展名，脚本、快捷方式和可执行类型更醒目。"),
      t("Windows 解码进程限制动态代码和远程库加载。目标卷无法保存下载来源标记时会提示。"),
    ],
  },
  {
    version: "0.29.1",
    date: "2026-11-22",
    changes: [
      t("主窗口恢复紧凑的独立标题栏、工具栏和档案列表。"),
      t("工具栏解压使用轻量浮层。深色外观改用石墨灰与琥珀黄。"),
    ],
  },
  {
    version: "0.29.0",
    date: "2026-11-22",
    changes: [
      t("统一标题栏和工具栏，归档视图直接显示两个常用解压入口。"),
      t("解压面板突出保存位置，高级选项按需展开。外观设置新增暖白 · 松绿配色。"),
    ],
  },
  {
    version: "0.28.0",
    date: "2026-11-22",
    changes: [
      t("macOS 访达新增「解压到当前文件夹」和「解压到…」，默认跳过同名项。"),
      t("精简访达解压界面，并将批量解压的保存位置移到顶部。"),
    ],
  },
  {
    version: "0.27.2",
    date: "2026-11-22",
    changes: [t("macOS 的右键菜单指引可直接打开访达的快速操作设置，并刷新已添加的操作。")],
  },
  {
    version: "0.27.1",
    date: "2026-11-22",
    changes: [t("macOS 启用访达右键菜单时弹出设置指引，可直接打开系统设置检查服务。")],
  },
  {
    version: "0.27.0",
    date: "2026-11-22",
    changes: [
      t("macOS 访达新增「用 UniZip 压缩」和「用 UniZip 打开」，可与「用 UniZip 解压」一起启用或关闭。"),
    ],
  },
  {
    version: "0.26.1",
    date: "2026-11-22",
    changes: [t("在窗口顶部显示当前版本号，点击即可查看更新记录。")],
  },
  {
    version: "0.26.0",
    date: "2026-11-22",
    changes: [
      t("单次和批量解压可合并到已有目录。"),
      t("同名文件可选择停止、跳过或覆盖，写入中断时保留已写入的结果。"),
    ],
  },
  {
    version: "0.25.0",
    date: "2026-11-22",
    changes: [
      t("新增快捷解压和智能解压，可直接输出唯一的顶层文件或目录。"),
      t("单次和批量任务可复用最近保存位置，并可设置默认输出方式。"),
    ],
  },
  {
    version: "0.24.0",
    date: "2026-11-22",
    changes: [
      t("ZIP 副本可重命名目录、移动文件或目录、新建空目录和替换文件内容。"),
    ],
  },
  {
    version: "0.23.0",
    date: "2026-11-22",
    changes: [
      t("按通配符成组选中条目，支持跨页匹配、反选和连续勾选。"),
      t("可单独校验所选文件，并从归档属性导出 UTF-8 目录清单。"),
    ],
  },
  {
    version: "0.22.0",
    date: "2026-11-22",
    changes: [
      t("可直接浏览内层归档，返回外层时保留目录、搜索、页次和勾选。"),
      t("可保存单次和批量解压的默认目录结构。"),
    ],
  },
  {
    version: "0.21.0",
    date: "2026-11-22",
    changes: [t("解压时可保留原目录、去掉唯一的外层目录或平铺文件。")],
  },
  {
    version: "0.20.0",
    date: "2026-11-22",
    changes: [t("归档条目新增右键菜单，支持直接将单个文件另存到指定位置。")],
  },
];

function initializeVersionDisplay() {
  const version = $("app-version");
  const dialog = $("release-notes");
  const entries = $("release-entries");

  if (/^Mac/.test(navigator.platform)) document.documentElement.dataset.macTitlebar = "";

  version.addEventListener("click", () => {
    if (modalOpen()) return;
    entryMenu.close();
    dialog.showModal();
    entries.scrollTop = 0;
  });
  $("release-close").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", drainPending);

  if (!tauri?.app?.getVersion) return;
  void tauri.app.getVersion().then(current => {
    version.textContent = "v" + current;
    version.setAttribute("aria-label", t("版本 v") + current + t("，查看更新记录"));
    entries.replaceChildren(...releases.map(release => {
      const section = element("section", "release");
      if (release.version === current) section.classList.add("current");
      const heading = element("div", "release-heading");
      const date = element("time", "", release.date);
      date.dateTime = release.date;
      heading.append(element("h3", "", "v" + release.version), date);
      const changes = element("ul");
      changes.append(...release.changes.map(change => element("li", "", change)));
      section.append(heading, changes);
      return section;
    }));
    version.hidden = false;
  }).catch(() => {});
}
