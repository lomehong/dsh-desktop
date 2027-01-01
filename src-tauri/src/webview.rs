//! 主窗口与 WebView 加固：导航只放行 本地加载页 与 当前 Harness origin（随机端口），
//! 其余 http(s) 一律交给系统浏览器；Harness 页面仅持有 capabilities/remote-harness.json
//! 放行的最小窗口控制/事件通道（decorum 窗控钮依赖），自定义命令另以调用方守卫约束。
use tauri::Manager;

use crate::runtime;

/// 本地加载页 / Tauri 内部地址（Windows 默认 app origin 为 http://tauri.localhost）。
pub fn is_local_url(u: &str) -> bool {
    u.starts_with("tauri://localhost")
        || u.starts_with("http://tauri.localhost")
        || u.starts_with("https://tauri.localhost")
        || u.starts_with("http://ipc.localhost")
        || u.starts_with("https://ipc.localhost")
        || u == "about:blank"
}

/// 顶条菜单命令通道的保留 host（RFC 2606 `.invalid` 永不解析；导航在 WebView2 的
/// NavigationStarting 阶段就被 on_navigation 拦截取消，早于 DNS，零网络请求）。
/// 用导航通道兜底而非依赖 IPC：harness 远程页调用自定义命令受 capabilities 语义
/// 影响，导航拦截不经过 IPC 面，天然可达。
pub const DESKTOP_CMD_HOST: &str = "dsh-desktop.invalid";

/// 顶条「应用」菜单的动作集。
#[derive(Debug, Clone, Copy)]
pub enum DesktopCmd {
    About,
    Settings,
    Quit,
}

/// 解析命令通道 URL `http://dsh-desktop.invalid/cmd/<name>`（纯函数便于单测）。
/// 仅认精确 host + `/cmd/` 前缀 + 白名单动作名；其余一律 None，走原有放行/外开
/// 逻辑。查询串/锚点容忍（name 截断在 `?`/`#`）。
fn desktop_cmd_of(url: &str) -> Option<DesktopCmd> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/')?;
    if host != DESKTOP_CMD_HOST {
        return None;
    }
    let name = path.strip_prefix("cmd/")?.split(['?', '#']).next()?;
    match name {
        "about" => Some(DesktopCmd::About),
        "settings" => Some(DesktopCmd::Settings),
        "quit" => Some(DesktopCmd::Quit),
        _ => None,
    }
}

/// 分发菜单命令。on_navigation 回调可能不在主线程，建窗统一投递主线程执行。
fn run_desktop_cmd(handle: &tauri::AppHandle, cmd: DesktopCmd) {
    let h = handle.clone();
    let _ = handle.run_on_main_thread(move || match cmd {
        DesktopCmd::About => {
            let _ = crate::about::open_about_window(&h);
        }
        DesktopCmd::Settings => {
            let _ = crate::settings::open_settings_window(&h);
        }
        DesktopCmd::Quit => {
            // 任务感知退出：与托盘退出同一守卫（系统关机跳过 / 对话框去重 / 有任务才问）
            std::thread::spawn(move || {
                if !crate::supervisor::confirm_before_interrupt(
                    &h,
                    "dsh 可能正在执行任务，或会话尚未结束。\n现在退出会中断这些任务，仍要退出吗？",
                ) {
                    return;
                }
                h.exit(0);
            });
        }
    });
}

/// 前缀必须是完整 origin：后面只能跟结尾、路径、查询或锚点，
/// 防止 `http://127.0.0.1:44182.evil.com` 这类前缀伪装。
fn same_origin(u: &str, origin: &str) -> bool {
    let Some(rest) = u.strip_prefix(origin) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

/// 无边框窗口：保留式顶栏带（v2，2026-09-09）。decorum 顶栏（全宽拖拽层 +
/// 三个 58×32 窗控钮）独占窗口顶部 40px，harness 页面整体让位到带下。
/// 【2026-09-25 起仅 macOS 沿用本方案】Windows 改走官方同款标题栏模式
/// （WINDOWS_TITLEBAR_MODE_JS）：页面自带 [data-windows-titlebar] 规则接管布局，
/// 外观对齐官方桌面客户端（侧栏色顶条 + 主内容 16px 圆角卡片 + 应用/编辑菜单）。
///
/// 为什么从 overlay 改回让位：0.1.11 曾以「主界面顶到 y=0」为由移除让位，当时
/// dsh 顶部两角没有功能 UI，overlay 相安无事；dsh 0.1.5+ 右侧栏的 dockkit 条带
/// 专职占据窗口右上角（「开始」tab、tab 关闭点、全屏/收起钮都在 y<40），overlay
/// 的窗控钮与全宽拖拽层和它结构性重叠——两套 ✕ 叠在一起，且点击被劫持（点
/// 「开始」tab = 最小化窗口，点侧栏收起 = 关窗口；decorum 容器 z 序最大，页面
/// 收不到事件）。只要页面顶部两角有功能 UI，带就是唯一让「拖拽区」与「页面
/// UI」不竞争的格局。设计文档：docs/plans/2026-09-09-titlebar-right-sidebar-collision-design.md
///
/// 实现要点（v0.1.9 transform 方案的硬化版）：
/// 1. 注入带 id 的 stylesheet 而非 inline style——对页面运行时 DOM 操作免疫；
/// 2. 带高单一来源 `--dsh-titlebar-h`：html 高度收缩、body 平移、decorum 反向
///    平移、模式角标回移共用，改带高只动一处；
/// 3. `html` 高度收缩到 `100% - 带` + `overflow:hidden`——dsh 前端是
///    `html,body,#root{height:100%}` 链（实测无 100vh 根），收缩后正好铺满带下
///    区域，底部状态栏零裁切；transform 的 40px 视觉溢出由 overflow:hidden
///    消除（v0.1.9 同款教训）；
/// 4. `body transform` 而非 padding：fixed 定位 overlay（模式角标、dockkit
///    floatHost `fixed inset:0` 浮窗）随之让位——浮窗标题不会藏进带里点不到；
///    body 成为 fixed 后代的包含块，`bottom:0` 仍贴窗口底；
/// 5. decorum 容器反向平移回窗口顶、高度抬到整带（拖拽区=整带）、按钮
///    flex-start 贴顶（decorum inline 是 end）；带底色继承 app 的
///    `--dsw-alias-bg-base`（定义在 body 上，随 dsh 深浅主题自动切换）；
///    底部 1px hairline（继承 `--dsw-alias-border-l1`）把顶带与页面分开——
///    用户草图指定：没有分隔线时顶带与页面连成一片，读不出标题栏。
///
/// 脚本自带端口守卫（协议 http 且带端口即生效，本地回环与远程网关一视同仁）：
/// 能加载进壳的页面只有导航守卫放行的已配对 origin，因此无需再校验具体 hostname；
/// tauri.localhost 加载页（非 http 协议）仍是空操作。
/// 仅 macOS 注册（Windows 走 WINDOWS_TITLEBAR_MODE_JS，此常量在 Windows 构建下
/// 为死代码故允许 dead_code；契约测试两平台都跑，需保持定义）。
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub const TITLEBAR_INSET_CSS: &str = r##"
(function () {
  // 端口守卫：任意带端口的 http 页面即视为守卫放行的 harness origin（本地回环或远程网关）。
  // 页面边界在导航守卫（只放行已配对 origin），此处无需也无法枚举具体 hostname；
  // 加载页 tauri.localhost 非 http 协议，天然空操作。
  if (location.protocol !== 'http:' || location.port === '') return;
  var apply = function () {
    var s = document.createElement('style');
    s.id = 'dsh-desktop-titlebar-inset';
    s.textContent =
      ':root{--dsh-titlebar-h:40px}' +
      // 100% 链收缩 + overflow:hidden：页面正好铺满带下区域，无底部裁切、无溢出滚动条
      'html{height:calc(100% - var(--dsh-titlebar-h)) !important;overflow:hidden !important}' +
      // body transform：fixed/absolute overlay（模式角标、dockkit 浮窗）一并让位；
      // body 成为 fixed 后代的包含块，bottom:0 仍贴窗口底
      'body{margin:0 !important;height:100% !important;transform:translateY(var(--dsh-titlebar-h))}' +
      // decorum 容器随 body 平移了 +带，须反向平移回窗口顶；高度抬到整带（拖拽区=整带），
      // 按钮 flex-start 贴顶（decorum inline 是 end）；底色继承 app 的 bg-base token；
      // 底部 hairline（2026-09-09 用户草图）：让顶带读作独立标题栏而非页面空白，
      // box-sizing 使 1px 线画在 40px 带内（y=39..40），颜色继承 app 边框 token 随主题
      '[data-tauri-decorum-tb]{position:fixed !important;top:0 !important;left:0 !important;' +
      'width:100% !important;height:var(--dsh-titlebar-h) !important;box-sizing:border-box !important;' +
      'align-items:flex-start !important;' +
      'border-bottom:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.08)) !important;' +
      'transform:translateY(calc(0px - var(--dsh-titlebar-h)));' +
      'background:var(--dsw-alias-bg-base,#fff);z-index:2147483647 !important}';
    (document.head || document.documentElement).appendChild(s);
  };
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', apply);
  } else {
    apply();
  }
})();
"##;

/// Windows 官方同款标题栏模式（v3，2026-09-25）。Windows 专用；macOS 沿用上面的
/// 让位带方案（TITLEBAR_INSET_CSS，红绿灯布局不同）。
///
/// 目标外观（对照官方桌面客户端截图）：无边框窗口顶部一条 40px 顶条，左侧是侧栏
/// 折叠钮 + 「应用/编辑」菜单，右侧是窗控钮；主内容区是一块左上角 16px 圆角的
/// 卡片，衬在侧栏色的窗底上，侧栏与顶条连成一体。
///
/// 官方机制（deepseek-harness apps/desktop）：Electron preload（preload-windows.ts）
/// 给 html 打 `data-windows-titlebar` + `--dsh-windows-titlebar-height`，此后 dsh
/// 前端自带的 `[data-windows-titlebar]` 规则接管一切布局——frame 顶垫 40px 且整窗
/// 涂 sidebar-fill、顶条由 frame::before 画出（-webkit-app-region 拖拽）、中央列
/// 变 `border-radius:16px 0 0 0` 卡片、侧栏去分隔线、logo 行下沉、折叠钮进顶条。
/// 我们运行时安装的就是同一套前端包（规则已在产物 bundle 中实证），所以壳只负责
/// 「打开关」+ 补 Electron 有而 wry 没有的三件事：
///
/// 1. 属性点亮：初始化脚本运行于文档创建期，documentElement 可能尚未生成——
///    setInterval(0) 在解析间隙重试（官方 preload 同款「立刻 + DOMContentLoaded」
///    分段）。必须赶在页面脚本之前：AppFrame 渲染时读 hasAttribute 决定布局。
/// 2. decorum 容器收缩为右上窗控钮：透明底（透出页面涂的 sidebar-fill 顶条）、
///    去 hairline（官方顶条无分隔线）、无反向平移（body 不再让位）。绝不能保留
///    全宽容器：全宽拖拽层会劫持顶条上的折叠钮/菜单点击（v0.1.11 同款教训，
///    见 TITLEBAR_INSET_CSS 文档）；拖拽职责移交给第 3 条。
/// 3. 拖拽区：wry/WebView2 不支持 -webkit-app-region，官方顶条 ::before 的拖拽
///    声明在壳内无效。改打 Tauri 的 data-tauri-drag-region：该机制只在「事件
///    target 恰为带属性元素」时触发，AppFrame 根元素（内联
///    `--dsh-windows-sidebar-width` 样式变量是其唯一标记，仅标题栏模式下存在）
///    的 padding 区即顶条，点击 target 就是根元素本身；折叠钮/菜单/内容等子元素
///    不受影响。权限经 capabilities/remote-harness.json 的 start-dragging /
///    toggle-maximize 放行（decorum 同款通道，双击最大化由 Tauri 拖拽区自带）。
/// 4. 「应用/编辑」顶条菜单：对齐官方 preload-menu.ts——shadow DOM 隔离、
///    mousedown preventDefault 不把焦点拽出编辑器（官方注释原话 "without moving
///    focus out of the active editor"，编辑项的 execCommand 才有选区可用）。
///    「应用」三项命令双通道：首选 IPC（shell_open_about / shell_open_settings /
///    shell_quit 自定义命令，命令侧以「仅 main 窗」降级守卫）；远程页调用被拒或
///    IPC 不可达时回退导航命令通道（DESKTOP_CMD_HOST，on_navigation 拦截分发）。
/// 5. 前端支持探测与回退（2026-10-04，远程旧前端实报）：官方布局规则住在 dsh
///    前端 bundle——web-frontend@0.1.7-rc.2（npm latest 挂了数周的版本）的 dist
///    没有 [data-windows-titlebar] 规则集，0.2.x 起才有；连到旧版远程实例时壳侧
///    菜单/窗控悬空、左侧呈原生堆叠布局（「远程左侧与本地不一样」的根因）。
///    判定引擎按支持信号（样式表规则 → AppFrame 内联变量 → React 挂载仍无）分派
///    官方模式或壳侧回退：40px 让位带 + 左侧拖拽条 + 菜单挂带内（互不抢点击，
///    v0.1.11 教训），可逆（慢前端误判后探到信号即撤销，双态不叠加）。
pub const WINDOWS_TITLEBAR_MODE_JS: &str = r##"
(function () {
  // 端口守卫：同旧顶栏带方案——能加载进壳的 http 页面只有导航守卫放行的已配对
  // origin（本地回环或远程网关）；加载页 tauri.localhost 非 http 协议，天然空操作。
  if (location.protocol !== 'http:' || location.port === '') return;
  // 官方 preload-windows.ts 仅 win32 生效；macOS 红绿灯布局不同，壳侧不注册本脚本。
  if (!/Windows/i.test(navigator.userAgent)) return;

  // ── 前端支持探测：官方布局规则住在 dsh 前端 bundle，壳只负责开开关——远程实例
  // 可能运行旧版 dsh（2026-10-04 对照包实证：web-frontend@0.1.7-rc.2 的 dist 无
  // [data-windows-titlebar] 规则集，0.2.x 起才有），此时壳侧菜单/窗控会悬空在
  // 原生堆叠布局上（用户报告「远程左侧与本地不一样」的根因）。支持信号按速度排序：
  // ① 样式表规则（CSS bundle 加载完即可判定，早于 React 首帧）；② AppFrame 根
  // 内联变量 --dsh-windows-sidebar-width（仅支持模式的前端渲染，与样式提交原子发生）。
  var stylesheetHasTitlebarRule = function () {
    try {
      var sheets = document.styleSheets;
      for (var i = 0; i < sheets.length; i++) {
        var rules = null;
        try { rules = sheets[i].cssRules; } catch (e) { continue; }
        if (!rules) continue;
        for (var j = 0; j < rules.length; j++) {
          var sel = rules[j].selectorText;
          if (sel && sel.indexOf('data-windows-titlebar') >= 0) return true;
        }
      }
    } catch (e) { /* 尚未加载：留待下轮 */ }
    return false;
  };
  var frameMarker = function () {
    return document.querySelector('[style*="--dsh-windows-sidebar-width"]');
  };

  // ── decorum 收缩为右上窗控钮（官方/回退两路径共用；底色由回退路径覆盖）──
  var shrinkDecorum = function () {
    if (document.getElementById('dsh-desktop-titlebar-mode')) return;
    var s = document.createElement('style');
    s.id = 'dsh-desktop-titlebar-mode';
    s.textContent =
      '[data-tauri-decorum-tb]{position:fixed !important;top:0 !important;right:0 !important;' +
      'left:auto !important;width:auto !important;height:40px !important;box-sizing:border-box !important;' +
      'align-items:flex-start !important;background:transparent !important;border-bottom:none !important;' +
      'transform:none !important;z-index:2147483647 !important}';
    (document.head || document.documentElement).appendChild(s);
  };

  // ── 拖拽区：AppFrame 根元素打 data-tauri-drag-region（仅官方模式；回退模式页面
  // 未让位，内容区绝不可拖）。React 挂载后才有，观察 DOM。──
  var marked = null;
  var markDragRegion = function () {
    if (marked && marked.isConnected) return true;
    var el = frameMarker();
    if (!el) {
      var rootEl = document.getElementById('root');
      el = rootEl && rootEl.firstElementChild;
    }
    if (!el) return false;
    el.setAttribute('data-tauri-drag-region', '');
    marked = el;
    return true;
  };
  var watchDragRegion = function () {
    if (markDragRegion()) return;
    var mo = new MutationObserver(function () {
      if (markDragRegion()) mo.disconnect();
    });
    mo.observe(document.documentElement, { childList: true, subtree: true });
  };

  // ── dockkit 停靠面板对齐（右侧栏层，套件插件注册的顶条 tab / 悬浮把手都在这层）：
  // 【2026-09-28 修正：官方模式下移量 40px → 0】绝对定位相对包含块的 **padding 盒**定位，
  // 而 frame 自带 padding-top:40px——abs top:0 本来就落在顶条下方，不会重叠。
  // 旧的 top:40px 是 overlay 时代（body transform 让位、frame 无 padding）的
  // 遗留量：在 padding 模式下变成双重偏移，恰好把面板多压低一个标题栏高度。
  // 它只在面板插件渲染出 abs 图层时命中（该图层的出现与否取决于 CSS 视口
  // 宽度），这就是用户看到的「偏移随分辨率变化」。归零 = 任何模式下都与
  // 对话区同顶。面板类名是 CSS Modules 哈希（随版本变），用子元素 data-*
  // 反查最近的三边贴边容器改内联 top；插件加载晚于首帧，定时窗口内重试。
  // 下移量由 dockTop 单一来源随模式切换：官方 0；回退模式（旧前端、body transform
  // 让位、frame 无 padding）回到 overlay 时代几何，须为一个带高——模式翻转
  // （undoFallback）时重跑。贴边判定放行 top 0/40 两态，保证翻转后仍能重命中。
  var dockTop = '0px';
  var dockTries = 0;
  var dockFixOnce = function () {
    var el = document.querySelector(
      '[data-dockkit-tab],[data-dockkit-host],[data-dockkit-pane],[data-dockkit-empty]'
    );
    if (!el) return false;
    var p = el.parentElement;
    while (p && p !== document.body) {
      var cs = getComputedStyle(p);
      if ((cs.position === 'absolute' || cs.position === 'fixed') &&
          cs.right === '0px' && cs.bottom === '0px' &&
          (cs.top === '0px' || cs.top === '40px')) {
        p.style.setProperty('top', dockTop);
        return true;
      }
      p = p.parentElement;
    }
    return false;
  };
  var dockTimer = setInterval(function () {
    dockTries += 1;
    if (dockFixOnce() || dockTries > 60) clearInterval(dockTimer);
  }, 1000);

  // ── 应用/编辑菜单：shadow DOM 隔离页面样式；mousedown preventDefault 保焦点 ──
  // top 随模式：官方 0；回退模式（body 让位平移 +带高）反向偏移住进让位带。
  // 重复调用 = 仅重定位（模式翻转时），不重复创建。
  var menubarHost = null;
  var menubarTop = function () {
    return fallbackApplied ? 'calc(0px - var(--dsh-titlebar-h,0px))' : '0px';
  };
  var installMenubar = function () {
    if (menubarHost) {
      menubarHost.style.top = menubarTop();
      return;
    }
    // 「应用」菜单命令：首选 IPC（自定义命令不受 capabilities 约束）；远程页调用被
    // 拒/不可达时回退导航通道——location 指向保留 host（RFC 2606 .invalid 永不解析），
    // 壳的 on_navigation 在 DNS 之前分发命令并取消导航，页面原地不动、零网络请求
    // （harness 产物未注册 beforeunload，回退不会触发离页确认）。
    var sendCmd = function (name) {
      var fallback = function () {
        location.href = 'http://dsh-desktop.invalid/cmd/' + name;
      };
      try {
        var i = window.__TAURI_INTERNALS__;
        if (i && typeof i.invoke === 'function') {
          Promise.resolve(i.invoke('shell_' + name)).catch(fallback);
          return;
        }
      } catch (e) { /* IPC 不可达：走导航回退 */ }
      fallback();
    };
    var edit = function (name, arg) {
      try { document.execCommand(name, false, arg || null); } catch (e) {}
    };
    var paste = function () {
      try {
        if (navigator.clipboard && navigator.clipboard.readText) {
          navigator.clipboard.readText().then(function (t) {
            if (t) edit('insertText', t);
          }).catch(function () { /* 剪贴板读取被拒：静默 */ });
        }
      } catch (e) {}
    };
    var host = document.createElement('div');
    host.id = 'dsh-desktop-menubar-host';
    menubarHost = host;
    // left 跟随前端变量：侧栏收起时官方 SidebarRoot.module.css 会把它从默认
    // 48px 改成 84px（给收起态顶条的「新会话」钮让位），写死 48px 会与之重叠；
    // top 随模式（官方 0 / 回退住进让位带）
    host.style.cssText = 'position:fixed;top:' + menubarTop() + ';left:var(--dsh-windows-menu-start,48px);height:40px;z-index:2147483646;pointer-events:none;';
    var sr = host.attachShadow({ mode: 'open' });
    var st = document.createElement('style');
    st.textContent =
      '.bar{display:flex;gap:2px;height:40px;align-items:center;position:relative;pointer-events:auto;}' +
      '.btn{appearance:none;border:0;background:none;height:28px;padding:0 10px;border-radius:6px;' +
      'font:13px/28px var(--dsw-font-family,system-ui,"Microsoft YaHei",sans-serif);' +
      'color:var(--dsw-alias-label-secondary,#b8bdc7);cursor:default;user-select:none;}' +
      '.btn:hover,.btn[data-open]{color:var(--dsw-alias-label-primary,#e8ecf1);' +
      'background:var(--dsw-alias-interactive-bg-hover,rgba(255,255,255,.08));}' +
      '.wrap{position:relative;}' +
      '.panel{position:absolute;top:34px;left:0;min-width:208px;padding:5px;box-sizing:border-box;' +
      'background:var(--dsw-specific-menu,#2c2c2e);' +
      // 官方菜单底色 token 本身带 alpha（浅色 #f8f9faf0），靠毛玻璃糊掉背后内容；
      // 不加 backdrop-filter 会透出页面文字（实机反馈 2026-09-26）
      'backdrop-filter:var(--dsw-menu-backdrop-filter,blur(40px) saturate(150%));' +
      'border:1px solid var(--dsw-alias-border-l2,rgba(255,255,255,.1));' +
      'border-radius:12px;box-shadow:0 12px 40px rgba(0,0,0,.35);pointer-events:auto;}' +
      '.item{height:32px;line-height:32px;padding:0 10px;border-radius:8px;font-size:13px;' +
      'color:var(--dsw-alias-label-primary,#e8e8e8);white-space:nowrap;cursor:default;user-select:none;}' +
      '.item:hover{background:var(--dsw-alias-interactive-bg-hover,rgba(255,255,255,.08));}' +
      '.sep{height:1px;margin:4px 6px;background:var(--dsw-alias-border-l1,rgba(255,255,255,.08));}';
    sr.appendChild(st);
    var bar = document.createElement('div');
    bar.className = 'bar';
    bar.setAttribute('role', 'menubar');
    sr.appendChild(bar);
    var openWrap = null, openBtn = null;
    var closeAll = function () {
      if (openWrap && openWrap.parentNode) openWrap.parentNode.removeChild(openWrap);
      if (openBtn) openBtn.removeAttribute('data-open');
      openWrap = null;
      openBtn = null;
    };
    var toggle = function (btn, fill) {
      var wrap = btn.parentNode;
      if (openBtn === btn) { closeAll(); return; }
      closeAll();
      var panel = document.createElement('div');
      panel.className = 'panel';
      panel.setAttribute('role', 'menu');
      fill(panel);
      wrap.appendChild(panel);
      btn.setAttribute('data-open', '');
      openWrap = panel;
      openBtn = btn;
    };
    var item = function (label, fn) {
      var el = document.createElement('div');
      el.className = 'item';
      el.setAttribute('role', 'menuitem');
      el.textContent = label;
      el.addEventListener('click', function () { closeAll(); fn(); });
      return el;
    };
    var sep = function () {
      var el = document.createElement('div');
      el.className = 'sep';
      return el;
    };
    var button = function (label, fill) {
      var wrap = document.createElement('span');
      wrap.className = 'wrap';
      var btn = document.createElement('button');
      btn.className = 'btn';
      btn.textContent = label;
      btn.setAttribute('role', 'menuitem');
      btn.setAttribute('aria-haspopup', 'menu');
      // 官方同款：mousedown preventDefault，焦点不离开编辑器，选区/撤销栈不丢
      btn.addEventListener('mousedown', function (e) { e.preventDefault(); });
      btn.addEventListener('click', function () { toggle(btn, fill); });
      wrap.appendChild(btn);
      return wrap;
    };
    bar.appendChild(button('应用', function (panel) {
      panel.appendChild(item('关于 DSH Desktop', function () { sendCmd('about'); }));
      panel.appendChild(item('设置', function () { sendCmd('settings'); }));
      panel.appendChild(sep());
      panel.appendChild(item('退出', function () { sendCmd('quit'); }));
    }));
    bar.appendChild(button('编辑', function (panel) {
      panel.appendChild(item('撤销', function () { edit('undo'); }));
      panel.appendChild(item('重做', function () { edit('redo'); }));
      panel.appendChild(sep());
      panel.appendChild(item('剪切', function () { edit('cut'); }));
      panel.appendChild(item('复制', function () { edit('copy'); }));
      panel.appendChild(item('粘贴', paste));
      panel.appendChild(sep());
      panel.appendChild(item('全选', function () { edit('selectAll'); }));
    }));
    // 点外面 / Esc 收起（capture：先于页面内可能的 stopPropagation）
    document.addEventListener('pointerdown', function (e) {
      if (openBtn && !(e.target && host.contains(e.target))) closeAll();
    }, true);
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && openBtn) closeAll();
    }, true);
    var mount = function () {
      if (!document.body || document.getElementById('dsh-desktop-menubar-host')) return;
      document.body.appendChild(host);
    };
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', mount);
    } else {
      mount();
    }
  };

  // ── 属性点亮：必须赶在页面脚本（React 首帧）之前。初始化脚本运行于文档创建期，
  // documentElement 可能尚未生成——setInterval(0) 在解析间隙重试（官方 preload
  // 同款「立刻 + 稍后」分段；带 10s 上限兜底，防止异常页空转）。属性对旧前端是
  // 惰性（无规则读取），先打上不做最终判定——官方/回退由下方判定引擎决定。
  var markAttr = function () {
    if (!document.documentElement) return false;
    document.documentElement.dataset.windowsTitlebar = '';
    document.documentElement.style.setProperty('--dsh-windows-titlebar-height', '40px');
    return true;
  };
  if (!markAttr()) {
    var t0 = setInterval(function () {
      if (markAttr()) clearInterval(t0);
    }, 0);
    setTimeout(function () { clearInterval(t0); }, 10000);
  }

  // ── 回退路径：壳侧让位带（旧前端缺 [data-windows-titlebar] 规则时的系统性兜底）──
  // 40px 让位带 = html 高度收缩 + body transform 平移（TITLEBAR_INSET_CSS 的
  // Windows 版）。全宽拖拽容器会劫持带内点击（v0.1.11 教训），拆成互不重叠的
  // 三件套：decorum 维持右上收缩（补不透明底 + 底部 hairline 与拖拽条连成一线）、
  // 左侧拖拽条（data-tauri-drag-region 仅在事件 target 恰为该元素时触发，Tauri
  // 语义天然不抢子元素点击）、菜单挂带内（fixed top 反向偏移一个带高）。
  // 可逆：慢加载的新前端被 20s 兜底误判后，仍会继续观察——探到支持信号即整体
  // 撤销（undoFallback）切官方模式，双态不叠加。
  var fallbackApplied = false;
  var strip = null;
  var supportedPath = function () {
    shrinkDecorum();
    watchDragRegion();
    installMenubar();
  };
  var applyFallback = function () {
    if (fallbackApplied) return;
    fallbackApplied = true;
    document.documentElement.dataset.dshTitlebarFallback = '';
    shrinkDecorum();
    var s = document.createElement('style');
    s.id = 'dsh-desktop-titlebar-fallback';
    s.textContent =
      ':root{--dsh-titlebar-h:40px}' +
      'html{height:calc(100% - var(--dsh-titlebar-h)) !important;overflow:hidden !important;' +
      'background:var(--dsw-alias-bg-base,#16181d)}' +
      'body{margin:0 !important;height:100% !important;transform:translateY(var(--dsh-titlebar-h))}' +
      '[data-tauri-decorum-tb]{background:var(--dsw-alias-bg-base,#16181d) !important;' +
      'border-bottom:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.08)) !important}';
    (document.head || document.documentElement).appendChild(s);
    var mountStrip = function () {
      if (!document.body) return false;
      if (!strip) {
        strip = document.createElement('div');
        strip.setAttribute('data-tauri-drag-region', '');
        // box-sizing 使 hairline 画在 40px 带内；与右侧 decorum 角的分隔线连成一线
        strip.style.cssText = 'position:fixed;top:calc(0px - var(--dsh-titlebar-h,0px));left:0;' +
          'right:174px;height:var(--dsh-titlebar-h,0px);box-sizing:border-box;' +
          'border-bottom:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.08));z-index:2147483645;';
      }
      if (!strip.isConnected) document.body.appendChild(strip);
      return true;
    };
    if (!mountStrip()) document.addEventListener('DOMContentLoaded', mountStrip);
    dockTop = 'var(--dsh-titlebar-h,0px)';
    dockTries = 0;
    dockFixOnce();
    installMenubar();
  };
  var undoFallback = function () {
    if (!fallbackApplied) return;
    fallbackApplied = false;
    delete document.documentElement.dataset.dshTitlebarFallback;
    var s = document.getElementById('dsh-desktop-titlebar-fallback');
    if (s && s.parentNode) s.parentNode.removeChild(s);
    if (strip && strip.parentNode) strip.parentNode.removeChild(strip);
    dockTop = '0px';
    dockFixOnce();
    supportedPath();
  };

  // ── 判定引擎：200ms 轮询。支持信号（样式表规则 / AppFrame 标记）任一出现 →
  // 官方模式；React 已挂载（#root 有子元素——样式提交与标记原子发生）仍无信号
  // → 回退；20s 兜底回退。回退后继续观察 60s：慢加载新前端的误判自救。
  var decided = false;
  var ticks = 0;
  var poll = setInterval(function () {
    ticks += 1;
    if (!decided) {
      if (stylesheetHasTitlebarRule() || frameMarker()) {
        decided = true;
        supportedPath();
        return;
      }
      var rootEl = document.getElementById('root');
      if ((rootEl && rootEl.children.length > 0) || ticks >= 100) {
        decided = true;
        if (frameMarker()) { supportedPath(); } else { applyFallback(); }
      }
      return;
    }
    if (fallbackApplied) {
      if (frameMarker() || stylesheetHasTitlebarRule()) {
        undoFallback();
      } else if (ticks >= 300) {
        clearInterval(poll);
      }
      return;
    }
    clearInterval(poll);
  }, 200);
})();
"##;


/// 右侧边栏卡片化（2026-09-27 用户反馈：dockkit 停靠面板平铺无底色，内容首行被
/// 38px 的 dockkit 条带（文件 tab + 「开始」/分栏/全屏/收起钮）压低，与对话区的
/// 顶部/高度读作两张不对齐的卡）。壳侧给停靠 pane 补卡片底色：白底 + 12px 圆角 +
/// 软阴影 + 右侧留边 + 圆角裁剪；条带背景透明融入卡片首行工具栏。
///
/// 对齐策略（2026-09-28 二次修正：「高度不同且随分辨率变化」）：**构造性对齐**——
/// pane 上下不留 inset（margin: 0 12px），顶/底与所在列的内容盒严丝合缝。任何
/// 环境下（dockFix 内联补丁命中与否、任意分辨率/DPI/窗口尺寸）两侧表面的顶底
/// 都由同一段布局流决定，不依赖任何常量假设，因此不存在随分辨率变化的偏差。
///
/// 圆角：Windows 标题栏模式下官方规则只给中央列 `16px 0 0 0`（左上角），右侧栏
/// 打开时右上角是原生直角、与卡片语言不配。AppFrame 根元素带稳定内联变量
/// `--dsh-windows-sidebar-width`（仅标题栏模式存在，dockFix 同款锚点），结构
/// 选择中央列（最后一个元素子）补全四角 16px。
///
/// 适配纪律（dockFix 同款）：**CSS Modules 类名是哈希、随 dsh 版本变，壳侧规则
/// 只允许依赖稳定的 data-* 属性、内联变量标记与结构关系**——
/// - pane：`[data-dockkit-pane]`（dockkit 自有属性，dockFix 也在用）；
/// - 条带：`> [data-dockkit-strip]`（dockkit 自有属性）；
/// - 内容体：`> :not([data-dockkit-strip])`（pane 的直接子元素只有条带与内容体，
///   结构关系比哈希类名稳定）；
/// - 中央列：AppFrame 根的内联变量标记 + 「最后一个元素子」。
/// 样式表带 id 防重（对页面运行时 DOM 操作免疫，TITLEBAR_INSET_CSS 同款）；
/// 纯 CSS 规则（非 inline style），对 React 重渲染免疫，晚挂载的 pane 自动命中。
/// 浮动面板（float）不带 data-dockkit-pane 属性，天然不受影响（IM 协同弹窗等）。
pub const SIDEBAR_CARD_CSS: &str = r##"
(function () {
  // 端口守卫：同其它注入脚本——加载页 tauri.localhost 非 http 协议，天然空操作。
  if (location.protocol !== 'http:' || location.port === '') return;
  var apply = function () {
    if (document.getElementById('dsh-desktop-sidebar-card')) return;
    var s = document.createElement('style');
    s.id = 'dsh-desktop-sidebar-card';
    s.textContent =
      // 停靠 pane 卡片化：上下零 inset（与所在列内容盒严丝合缝，任意分辨率顶底对齐）
      '[data-dockkit-pane]{margin:0 12px;border-radius:12px;' +
      'background:var(--dsw-alias-bg-layer-1);box-shadow:var(--dsw-elevation-soft);overflow:hidden}' +
      '[data-dockkit-pane] > [data-dockkit-strip]{background:transparent}' +
      '[data-dockkit-pane] > :not([data-dockkit-strip]){background:transparent}' +
      // 中央列四角圆角：官方规则只给左上 16px，右侧栏打开时右上直角与卡片不配。
      // 实测 AppFrame 有五个子元素（sidebarCol/centerCol/rightbarCol/overlayLayer/
      // handle），按子元素挑中央列不稳定——直接给 AppFrame 根（稳定内联变量锚点）
      // 整体 16px 圆角：frame 自带 overflow:hidden，一次把所有子列的外角都裁圆
      '[data-windows-titlebar] [style*="--dsh-windows-sidebar-width"]{border-radius:16px !important}';
    (document.head || document.documentElement).appendChild(s);
  };
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', apply);
  } else {
    apply();
  }
})();
"##;

/// decorum 顶栏按钮原本用 Segoe Fluent Icons 的 PUA 字符（\uE921 最小化、
/// \uE922/\uE923 最大化、\uE8BB 关闭），该字体在很多机器上不命中而显示豆腐块。
/// 替换策略：保持 decorum 自己注入 PUA 字符不变（最大化按钮在窗口最大化时
/// decorum 已经会自动切换 \uE922 ↔ \uE923），只通过 CSS 把字符缩小成更接近
/// 原生 Windows 标题栏按钮的视觉密度——避免占满 58x32 按钮中心。
pub const DECORUM_ICON_CSS: &str = r##"
(function () {
  var apply = function () {
    var s = document.createElement('style');
    s.textContent =
      '.decorum-tb-btn{font-size:10px !important;line-height:1;display:flex !important;' +
      'align-items:center !important;justify-content:center !important;' +
      'color:var(--dsw-alias-label-tertiary,#9aa3af) !important;' +
      // decorum 默认 font-family: 'Segoe Fluent Icons', 'Segoe MDL2 Assets'
      // 缺一即豆腐块；改为多级回退链确保任意 Windows 都命中（Segoe MDL2 Assets 至少 Win7+ 必有）
      'font-family:"Segoe Fluent Icons","Segoe MDL2 Assets","SegoeIcons","Segoe Symbol","Segoe UI Symbol",sans-serif !important}' +
      '.decorum-tb-btn:hover{color:var(--dsw-alias-label-primary,#e8ecf1) !important}' +
      '#decorum-tb-close:hover{background-color:rgba(232,17,35,0.85) !important;color:#fff !important}';
    (document.head || document.documentElement).appendChild(s);
  };
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', apply);
  } else {
    apply();
  }
})();
"##;

/// 兜底 polyfill：仅当缺失且 `crypto.getRandomValues` 可用时，用同一密码学随机源
/// 实现同语义 UUIDv4——只补缺，安全上下文（本地回环/https）的原生实现永远不被覆盖。
/// 远程页面现已经本地回环反代加载（origin 天然安全上下文），此脚本平时为空操作；
/// 保留作保险，覆盖极老内核等意外场景。
pub const SECURE_CONTEXT_SHIM_JS: &str = r##"
(function () {
  try {
    if (typeof crypto !== 'undefined'
      && typeof crypto.randomUUID !== 'function'
      && typeof crypto.getRandomValues === 'function') {
      var buf = new Uint8Array(16);
      crypto.randomUUID = function () {
        crypto.getRandomValues(buf);
        buf[6] = (buf[6] & 0x0f) | 0x40; // version 4
        buf[8] = (buf[8] & 0x3f) | 0x80; // variant 10
        var h = Array.prototype.map.call(buf, function (x) {
          return x.toString(16).padStart(2, '0');
        }).join('');
        return h.slice(0, 8) + '-' + h.slice(8, 12) + '-' + h.slice(12, 16)
          + '-' + h.slice(16, 20) + '-' + h.slice(20);
      };
    }
  } catch (e) { /* crypto 不可用的极端环境：维持原状 */ }
})();
"##;

/// 老 WebKit 兼容垫片（2026-09-11 实机事故：dsh 0.1.5-rc 升级后启动屏
/// 「Failed to load plugins / Can't find variable: Iterator」）：macOS < 15.4
/// （Safari/WebKit < 18.4）缺 ES2025 `Iterator` helpers，而 dsh 客户端插件 bundle
/// （pdfjs-dist 6.x 等）在**模块顶层**做 `typeof Iterator.prototype.join` 特性检测——
/// 对未声明的 Iterator 做成员访问会直接 ReferenceError，整个插件 import 失败。
/// `Math.sumPrecise`（ES2026）同属该内核缺失、pdf.js 运行时代码路径直接调用，
/// 一并补齐。契约与 SECURE_CONTEXT_SHIM_JS 一致：仅缺失时补，原生实现
/// （Safari 18.4+/Chromium 122+）永不覆盖；try/catch 包裹，极端环境不抛错。
pub const WEBKIT_ES2025_SHIM_JS: &str = r##"
(function () {
  try {
    if (typeof globalThis.Iterator === 'undefined') {
      var wrap = function (it) {
        var out = Object.create(Iterator.prototype);
        out.next = function () { return it.next(); };
        return out;
      };
      var Iterator = function Iterator() {};
      Iterator.prototype[Symbol.iterator] = function () { return this; };
      Iterator.from = function (src) {
        var it = src;
        if (it === null || it === undefined) throw new TypeError('Iterator.from: source is not iterable');
        if (typeof it.next !== 'function') {
          if (typeof it[Symbol.iterator] !== 'function') throw new TypeError('Iterator.from: source is not iterable');
          it = it[Symbol.iterator]();
        }
        if (typeof it[Symbol.iterator] !== 'function') {
          it[Symbol.iterator] = function () { return this; };
        }
        return wrap(it);
      };
      var chain = function (name, gen) {
        Iterator.prototype[name] = function () {
          return wrap(gen.apply(null, [this].concat([].slice.call(arguments))));
        };
      };
      var terminal = function (name, fn) {
        Iterator.prototype[name] = function () {
          return fn.apply(null, [this].concat([].slice.call(arguments)));
        };
      };
      chain('map', function* (self, fn) { var i = 0; for (var v of self) yield fn(v, i++); });
      chain('filter', function* (self, fn) { var i = 0; for (var v of self) if (fn(v, i++)) yield v; });
      chain('take', function* (self, n) {
        n = Math.max(0, Math.trunc(n) || 0);
        if (n === 0) return;
        var i = 0;
        for (var v of self) { yield v; if (++i >= n) return; }
      });
      chain('drop', function* (self, n) {
        n = Math.max(0, Math.trunc(n) || 0);
        var i = 0;
        for (var v of self) if (i++ >= n) yield v;
      });
      chain('flatMap', function* (self, fn) { var i = 0; for (var v of self) yield* fn(v, i++); });
      terminal('toArray', function (self) { var out = []; for (var v of self) out.push(v); return out; });
      terminal('forEach', function (self, fn) { var i = 0; for (var v of self) fn(v, i++); });
      terminal('some', function (self, fn) { var i = 0; for (var v of self) if (fn(v, i++)) return true; return false; });
      terminal('every', function (self, fn) { var i = 0; for (var v of self) if (!fn(v, i++)) return false; return true; });
      terminal('find', function (self, fn) { var i = 0; for (var v of self) if (fn(v, i++)) return v; });
      terminal('reduce', function (self, fn, init) {
        var has = arguments.length > 2, acc = init, i = 0;
        for (var v of self) {
          if (!has) { has = true; acc = v; continue; }
          acc = fn(acc, v, i++);
        }
        if (!has) throw new TypeError('reduce of empty Iterator with no initial value');
        return acc;
      });
      terminal('join', function (self, sep) {
        var out = [];
        for (var v of self) out.push(v);
        return out.join(sep);
      });
      globalThis.Iterator = Iterator;
    }
    if (typeof Math.sumPrecise !== 'function') {
      Math.sumPrecise = function (values) {
        var sum = 0, c = 0;
        for (var v of values) {
          v = Number(v);
          var t = sum + v;
          c += Math.abs(sum) >= Math.abs(v) ? (sum - t + v) : (v - t + sum);
          sum = t;
        }
        return sum + c;
      };
    }
  } catch (e) { /* 极端环境：保持原状，不影响页面自身脚本 */ }
})();
"##;

/// 套件安装进度浮层（2026-09-10 用户反馈：托盘点击后长时间无任何可见反馈，
/// 失败时的原因也只在托盘 tooltip 里）。壳在关键阶段调 `w.eval` 驱动本浮层：
/// 显示当前阶段与已完成步骤，失败时把可读原因直接留在屏幕上。
///
/// 设计要点：
/// - 只注入 API，不自动显示——壳决定何时 show/step/done/fail/hide；
/// - `pointer-events:none`：纯展示，不挡用户操作（失败态给一个可点关闭按钮）；
/// - 主题跟随 app：挂在 body 下，直接吃 `--dsw-alias-*` token（深浅主题自动适配）；
/// - 端口守卫同其它注入脚本：加载页（非 http）空操作；
/// - 页面导航（重启进入加载页）后文档重建，浮层自然消失——重启阶段由加载页
///   自身的进度 UI 接管，无需跨文档保活。
pub const SUITE_PROGRESS_JS: &str = r##"
(function () {
  if (location.protocol !== 'http:' || location.port === '') return;
  var box = null, titleEl = null, stepEl = null, spinner = null, closer = null;
  function ensure() {
    if (box || !document.body) return box;
    var s = document.createElement('style');
    s.textContent = '@keyframes dsh-suite-spin{to{transform:rotate(360deg)}}';
    (document.head || document.documentElement).appendChild(s);
    box = document.createElement('div');
    box.style.cssText = 'position:fixed;left:50%;top:16%;transform:translateX(-50%);' +
      'z-index:2147483646;min-width:300px;max-width:min(560px,86vw);padding:14px 16px;' +
      'border-radius:12px;display:none;gap:10px;align-items:flex-start;' +
      'background:var(--dsw-alias-bg-layer-1,#fff);color:var(--dsw-alias-label-primary,#0f1115);' +
      'border:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.12));' +
      'box-shadow:0 12px 40px rgba(0,0,0,.28);pointer-events:none;' +
      'font:13px/1.6 system-ui,"Microsoft YaHei",sans-serif;white-space:pre-wrap;';
    spinner = document.createElement('span');
    spinner.style.cssText = 'flex:none;width:14px;height:14px;margin-top:2px;border-radius:50%;' +
      'border:2px solid var(--dsw-alias-border-l1,rgba(0,0,0,.2));border-top-color:#4d6bfe;' +
      'animation:dsh-suite-spin .8s linear infinite;';
    var col = document.createElement('div');
    col.style.cssText = 'flex:1;min-width:0;';
    titleEl = document.createElement('div');
    titleEl.style.cssText = 'font-weight:650;';
    stepEl = document.createElement('div');
    stepEl.style.cssText = 'margin-top:4px;font-size:12px;opacity:.82;';
    col.appendChild(titleEl);
    col.appendChild(stepEl);
    closer = document.createElement('button');
    closer.textContent = '关闭';
    closer.style.cssText = 'display:none;flex:none;pointer-events:auto;cursor:pointer;' +
      'font:12px system-ui,sans-serif;padding:2px 10px;border-radius:6px;' +
      'border:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.2));background:transparent;' +
      'color:var(--dsw-alias-label-secondary,#666);';
    closer.onclick = function () { api.hide(); };
    box.appendChild(spinner);
    box.appendChild(col);
    box.appendChild(closer);
    document.body.appendChild(box);
    return box;
  }
  function put(t) {
    if (!ensure()) return;
    box.style.display = 'flex';
    if (typeof t === 'string' && t) stepEl.textContent = t;
  }
  var api = {
    show: function (t, detail) {
      if (!ensure()) return;
      titleEl.textContent = t || '数字分身套件';
      closer.style.display = 'none';
      spinner.style.display = 'block';
      stepEl.textContent = detail || '';
      box.style.display = 'flex';
    },
    step: function (t) { put(t); },
    done: function (t) {
      if (!ensure()) return;
      spinner.style.display = 'none';
      if (typeof t === 'string' && t) stepEl.textContent = t;
    },
    fail: function (t) {
      if (!ensure()) return;
      spinner.style.display = 'none';
      closer.style.display = 'block';
      titleEl.textContent = '数字分身套件安装失败';
      stepEl.textContent = t || '（无详细信息，见壳日志）';
      stepEl.style.color = 'var(--dsw-alias-label-error,#d4380d)';
    },
    hide: function () { if (box) box.style.display = 'none'; }
  };
  window.__dshSuiteProgress__ = api;
})();
"##;

/// 模式角标：窗口顶部居中常驻小徽标（「本地」/「远程 · 地址」），让用户一眼分辨
/// 当前连的是哪个实例。远程模式由代理本地应答 `/__remote/badge`（含展示地址）；
/// 本地模式该路径在本地 dsh 上 404 → 保持「本地」。仅装饰，pointer-events 关闭。
/// 居中定位的原因（2026-09-04）：macOS Overlay 红绿灯浮在窗口左上，角标原
/// `top:0;left:0` 与其重叠拥挤；顶部居中与任何平台窗口装饰都不冲突（Windows
/// decorum 按钮在右上，macOS 红绿灯在左上），因此不分平台统一居中 + 底部圆角。
/// 配色（2026-09-05）：深色主题下旧版 55% 透明深底几乎隐形（真实反馈），改为
/// 高不透明深玻璃底 + 1px 亮边框 + 投影（深浅主题都有轮廓），并加模式色点——
/// 本地绿点（本机实例）、远程蓝点 + 蓝底（网络实例），色彩语义不依赖文字。
/// 住进顶栏带（2026-09-09）：顶栏让位后 body 整体下移，角标挂在 body 下会随之
/// 落到页面首行上；cssText 用 `--dsh-titlebar-h` 反向平移回窗口顶，正好独居带内
/// （与 TITLEBAR_INSET_CSS 共用同一变量，见该常量文档）。
pub const MODE_BADGE_JS: &str = r##"
(function () {
  if (location.protocol !== 'http:' || location.port === '') return;
  var b = null, dot = null, label = null;
  function render(text, remote) {
    if (!b) {
      b = document.createElement('div');
      dot = document.createElement('span');
      dot.style.cssText = 'display:inline-block;width:6px;height:6px;border-radius:50%;' +
        'margin-right:5px;vertical-align:1px;';
      label = document.createElement('span');
      b.appendChild(dot);
      b.appendChild(label);
      // body 让位平移了 +带：角标须反向平移回窗口顶——住进顶栏带，不与页面首行同层
      b.style.cssText = 'position:fixed;top:0;left:50%;' +
        'transform:translate(-50%,calc(0px - var(--dsh-titlebar-h,0px)));' +
        'height:20px;line-height:20px;font-size:11px;padding:0 10px;border-radius:0 0 8px 8px;' +
        'border:1px solid rgba(255,255,255,.22);border-top:none;color:#eef3f8;' +
        'box-shadow:0 2px 8px rgba(0,0,0,.35);z-index:2147483646;pointer-events:none;' +
        'font-family:system-ui,"Microsoft YaHei",sans-serif;user-select:none;';
      document.body.appendChild(b);
    }
    dot.style.background = remote ? '#8ab4ff' : '#3ddc97';
    label.textContent = text;
    b.style.background = remote ? 'rgba(43,84,227,.88)' : 'rgba(13,18,26,.85)';
  }
  var apply = function () {
    render('本地', false);
    fetch('/__remote/badge').then(function (r) {
      return r.ok ? r.json() : null;
    }).then(function (j) {
      if (j && j.mode === 'remote') {
        render('远程 · ' + (j.address || ''), true);
      }
    }).catch(function () {});
  };
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', apply);
  } else {
    apply();
  }
})();
"##;

/// 清空 webview 浏览数据（cookie/localStorage 等，全 origin 生效）。
/// 远程连接前调用：webview 的 cookie 按**域名（不含端口）**存储，本地会话、
/// 历次配对、历次登录的 cookie 全部堆在 `127.0.0.1` 名下，反复叠加后单个请求的
/// Cookie 头会超过反代的 64KB 上限（日志实锤：`[代理] 头超过 64KB 上限，断开`），
/// 远程页面从此一个请求都发不出去——「凭证有效却连不上」的直接死因。
/// 清空后由连接流程的 `pair?token=` 与 web-auth 桥重新种齐所需 cookie；
/// 本地会话的 auth cookie 在切回本地时由壳侧换证自动重种，无需用户干预。
pub fn clear_browsing_data(app: &tauri::AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let result = w.clear_all_browsing_data();
    if let Some(mut log) = runtime::open_log_append() {
        use std::io::Write;
        let _ = match result {
            Ok(()) => writeln!(log, "[远程] 已清空 webview 浏览数据（Cookie 头瘦身，防 64KB 上限断开）"),
            Err(e) => writeln!(log, "[warn] 清空 webview 浏览数据失败: {e}"),
        };
    }
}

/// 主窗口 webview 的渲染挂起/恢复（WebView2 Controller 的 IsVisible 开关）。
///
/// 为什么需要它（2027-01-01 实测定案）：WebView2 只在 Controller 的 `IsVisible=false`
/// 时才停止渲染；wry 在窗口最小化（`WM_SIZE`/`SIZE_MINIMIZED` 分支）与窗口隐藏时
/// 都不改这个开关（wry webview2/mod.rs 只在建窗与 set_visible 调用），而
/// WebView2 不做原生窗口遮挡检测——最小化、关到托盘（`window.hide()`）之后页面
/// 照常合成。本机实测（dsh 0.4.1-alpha.2 + 用户 profile）：空闲页面持续产出约
/// 3.7 MB/s 的合成数据，渲染进程与 GPU 进程各占 10–16% 单核、DWM 再叠加一层数
/// 十 MHz 的重合成——对常驻托盘的应用是纯浪费。挂起后 WebView2 停止产出帧，
/// 页面脚本/定时器照常（`w.eval`、cookie 兜底、套件进度都不受影响），恢复显示
/// 时自动重绘。
///
/// 实现通道：`Manager::get_webview`（Controller 级可见性）被 tauri 的 `unstable`
/// 特性门控，稳定通道是 `with_webview` → `PlatformWebview::controller()` 直调
/// `SetIsVisible`。闭包经运行时投递主线程执行（Controller 方法要求 UI 线程）。
/// macOS 不需要：AppKit/WebKit 在窗口不可见时自然暂停渲染，保持原状。
///
/// 调用点约定：最小化（`Resized` + `is_minimized`）与关到托盘（`CloseRequested`
/// 的 hide 分支）挂起；一切把主窗口带回屏幕的路径（托盘 show/双击/二次启动/
/// JumpList/守护聚焦/导航回加载页与 harness）经 `show_main_window` 或显式
/// resume 恢复。只作用于 main——关于/设置等辅助窗页面静态、无持续合成，
/// 隐藏后本就零开销，无需挂起。
fn set_main_webview_rendering(app: &tauri::AppHandle, enabled: bool) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.with_webview(move |platform| {
            #[cfg(windows)]
            {
                let controller = platform.controller();
                unsafe {
                    let _ = controller.SetIsVisible(enabled);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (platform, enabled); // macOS：WebKit 自行暂停，无需干预
            }
        });
    }
}

pub fn suspend_main_rendering(app: &tauri::AppHandle) {
    set_main_webview_rendering(app, false);
}

pub fn resume_main_rendering(app: &tauri::AppHandle) {
    set_main_webview_rendering(app, true);
}

/// 把主窗口带回屏幕并恢复渲染。所有「显示主窗口」的路径统一走这里，
/// 避免挂起态下 show 了窗口却忘了放回 webview（表现为白屏）。
pub fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
        resume_main_rendering(app);
    }
}

/// 创建主窗口（程序化创建以挂导航守卫；配置文件中 windows 留空）。
/// 无边框：decorum 覆盖式标题栏（Windows 悬浮原生风格按钮；macOS Overlay 红绿灯）。
/// 标题栏注入脚本按平台分叉：Windows 走官方同款标题栏模式（WINDOWS_TITLEBAR_MODE_JS，
/// 侧栏色顶条 + 圆角内容卡片 + 应用/编辑菜单）；macOS 沿用让位带（TITLEBAR_INSET_CSS，
/// Harness 页面整体下移 40px，不被红绿灯/悬浮条遮挡）。
/// 脚本自带端口守卫（任意带端口的 http 页面生效——能加载进壳的只有导航守卫放行的
/// 已配对 origin，本地回环或远程网关皆适用），对 tauri.localhost
/// 加载页是空操作——v0.1.5 曾误判它会折坏加载页改为导航后 250ms eval 注入，
/// 那条路径有竞态（eval 可能落在导航完成前的旧页面上），此处恢复为一贯做法。
pub fn create_main_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    let handle = app.clone();
    let mut builder = tauri::WebviewWindowBuilder::new(
        app,
        "main",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("DSH Desktop")
    .inner_size(1280.0, 800.0)
    .min_inner_size(980.0, 640.0)
    .center();
    // Windows/Linux：创建期即去掉原生边框（decorum 的运行时 set_decorations 在程序化
    // 建窗场景下不生效，原生标题栏会与自定义按钮并存）；macOS 走 Overlay 红绿灯路线。
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.decorations(false);
    }
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }
    // 窗口/任务栏图标显式取运行时 bundle 图标（WM_SETICON 实时下发），不依赖
    // 「exe 资源 + 按路径缓存」通道——后者在覆盖升级后会被 Windows 图标缓存
    // 卡在旧图上（2026-09-26 实机：任务栏旧紫图标，exe 资源实际已是新鲸鱼）。
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon)?;
    }
    // 标题栏注入脚本按平台分叉（Windows 官方模式 v3 / macOS 让位带 v2）
    #[cfg(windows)]
    let builder = builder.initialization_script(WINDOWS_TITLEBAR_MODE_JS);
    #[cfg(not(windows))]
    let builder = builder.initialization_script(TITLEBAR_INSET_CSS);
    let window = builder
        .initialization_script(SIDEBAR_CARD_CSS)
        .initialization_script(MODE_BADGE_JS)
        .initialization_script(SUITE_PROGRESS_JS)
        .initialization_script(SECURE_CONTEXT_SHIM_JS)
        .initialization_script(WEBKIT_ES2025_SHIM_JS)
        .initialization_script(DECORUM_ICON_CSS)
        .on_navigation(move |url| {
            let u = url.as_str().to_string();
            // 顶条菜单命令通道（保留 host，DNS 之前拦截取消，页面原地不动）
            if let Some(cmd) = desktop_cmd_of(&u) {
                run_desktop_cmd(&handle, cmd);
                return false;
            }
            if is_local_url(&u) {
                return true;
            }
            let allowed = handle
                .state::<crate::AppState>()
                .origin
                .lock()
                .unwrap()
                .clone();
            if let Some(origin) = allowed {
                if same_origin(&u, &origin) {
                    return true;
                }
            }
            // 外部链接（含旧端口的失效地址）交给系统浏览器，绝不留在壳内
            if new_window_opens_externally(&url) {
                open_external(&u);
            }
            false
        })
        // window.open（target=_blank / 授权页 / 外链）不能像导航那样交给 on_navigation：
        // 不注册处理器时 wry 默认全部静默拦截（见 new_window_opens_externally 的注释）。
        // 策略与导航一致：http(s) 转系统浏览器后拒绝弹窗，壳内不出现第二个 webview。
        .on_new_window(move |url, _features| {
            if new_window_opens_externally(&url) {
                open_external(url.as_str());
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .build()?;
    use tauri_plugin_decorum::WebviewWindowExt;
    window.create_overlay_titlebar()?;
    // v0.1.28+ 应用保存的窗口位置/尺寸/显示器。失败静默：状态文件损坏或显示器已拔出
    // 等场景走默认（窗口构造器已设的 1280×800 center）；apply 已做显示器/越界夹紧。
    if let Some(state) = crate::window_state::load() {
        let outcome = crate::window_state::apply(&window, &state);
        if outcome != crate::window_state::ApplyOutcome::Applied {
            if let Some(mut log) = runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(
                    log,
                    "[窗口] 状态回放降级: {:?}（保存的显示器可能已拔出或位置越界）",
                    outcome
                );
            }
        }
    }
    Ok(())
}

/// 从 launch_url 提取 cookie 的 domain（纯函数便于单测）：剥 scheme/path，端口不属于
/// cookie domain（dsh 的 authority 绑定体现在 cookie 名的 sha256 里，domain 只需命中主机）。
/// 仅认 http（auth cookie 只属于 http 的 harness origin）。
fn cookie_domain_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split('/').next()?;
    let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// 由壳侧换证得到的 `name=value` 对构造 auth cookie（纯函数便于单测）。
/// domain 用裸主机名（host-only），Path=/；SameSite 对齐服务端签发（Strict）。
fn build_auth_cookie(launch_url: &str, pair: &str) -> Option<tauri::webview::Cookie<'static>> {
    let domain = cookie_domain_of(launch_url)?;
    let (name, value) = pair.split_once('=')?;
    if name.is_empty() || value.is_empty() {
        return None;
    }
    use tauri::webview::cookie::SameSite;
    Some(
        tauri::webview::Cookie::build((name.to_string(), value.to_string()))
            .domain(domain)
            .path("/")
            .same_site(SameSite::Strict)
            .http_only(true)
            .build(),
    )
}

/// 把主窗口导航到就绪的 Harness 服务。v0.1.2+ 的 launch_url 带一次性 token：
/// webview 跟随 303 → 服务端种下 HttpOnly cookie（默认 30 天，密钥存 DSH_HOME，
/// 跨重启有效）→ 落到干净的主界面；导航守卫按 origin 放行，`?token=` 属于
/// 同 origin 的路径/查询，不受影响。旧版无 token，等价于直接导航 origin。
/// 必须用原生 `navigate` 而非页面内 location.replace：后者是从 tauri.localhost
/// 发起的跨站导航，浏览器对跨站发起的请求不携带 SameSite=Strict 的 cookie，
/// 303 跟随会 401；原生导航等价于地址栏打开（无发起方），Strict 放行。
///
/// `auth_cookie`（本地模式）：壳侧换证得到的 `name=value` 对（readiness::exchange_cookie）。
/// 导航前 set_cookie 直接种进 webview 的 cookie store——macOS WKWebView 对「303 重定向
/// 响应携带的 Set-Cookie」落盘不可靠（实机故障：装后首启 401 裸文本页「authentication
/// required; reopen URL…」，Windows 正常），与其赌存储行为，壳自己换好证再导航；
/// Windows 上幂等无害（同值 cookie 覆盖）。远程模式传 None（网关凭证走自己的 pair?token 流程）。
pub fn navigate_to_harness(app: &tauri::AppHandle, launch_url: &str, auth_cookie: Option<&str>) {
    crate::status::update(app, "服务已就绪", false, true);
    if let Some(w) = app.get_webview_window("main") {
        if let Some(pair) = auth_cookie {
            match build_auth_cookie(launch_url, pair) {
                Some(cookie) => {
                    if let Err(e) = w.set_cookie(cookie) {
                        // 注入失败不阻断：webview 自行换证兜底（Windows 路径本来就能自愈）
                        if let Some(mut log) = crate::runtime::open_log_append() {
                            use std::io::Write;
                            let _ = writeln!(log, "[warn] auth cookie 注入失败: {e}");
                        }
                    } else if let Some(mut log) = crate::runtime::open_log_append() {
                        use std::io::Write;
                        let _ = writeln!(log, "[info] auth cookie 已注入（壳侧换证，pair 长度={}）", pair.len());
                    }
                }
                None => {
                    if let Some(mut log) = crate::runtime::open_log_append() {
                        use std::io::Write;
                        let _ = writeln!(
                            log,
                            "[warn] auth cookie 解析失败，跳过注入（url={launch_url} pair 长度={}）",
                            pair.len()
                        );
                    }
                }
            }
        } else if let Some(mut log) = crate::runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[info] 未取到 Set-Cookie，跳过 cookie 注入（旧版 dsh 或换证请求失败）");
        }
        match launch_url.parse() {
            Ok(url) => {
                if w.navigate(url).is_err() {
                    let _ = w.eval(&format!("location.replace('{launch_url}')"));
                }
            }
            Err(_) => {
                let _ = w.eval(&format!("location.replace('{launch_url}')"));
            }
        }
        // 服务重启/远程重连可能发生在最小化或托盘隐藏期间——放回渲染（幂等）
        resume_main_rendering(app);
        let _ = w.show();
        let _ = w.set_focus();
        // JS 兜底自愈：macOS 实测 WebKit 对「303 重定向 Set-Cookie」与 store 注入的
        // cookie 都不用于后续请求（v0.1.36/37 实机定案），页面会短暂落在 401 裸文本页。
        // 兜底用 document.cookie 直种同名 cookie（jar 里无同名 HttpOnly cookie 时浏览器
        // 允许）并 location.replace('/') 自愈。分 150ms/500ms/1200ms/2500ms 四次递进
        // 检查（各次幂等：命中一次即跳转，后续检查看到 text/html 零打扰），把 401 闪屏
        // 压到 ~150ms 量级；Windows 上 cookie 正常生效，页面是 html，检查全部空转。
        if let Some(pair) = auth_cookie {
            let w2 = w.clone();
            let escaped = serde_json_string(&format!("{pair}; path=/"));
            let url_owned = launch_url.to_string();
            std::thread::spawn(move || {
                for delay_ms in [150u64, 500, 1200, 2500] {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    let script = format!(
                        "(function(){{if(document.contentType==='text/plain'){{document.cookie={escaped};location.replace('/');}}}})()"
                    );
                    let _ = w2.eval(&script);
                }
                if let Some(mut log) = crate::runtime::open_log_append() {
                    use std::io::Write;
                    let _ = writeln!(log, "[info] JS cookie 兜底已布防（url={url_owned}）");
                }
            });
        }
    }
    // 主窗口带到前台：未读角标清零（D1）
    crate::tray::clear_unread(app);
}

/// 字符串转 JSON 字符串字面量（eval 内嵌转义）。
fn serde_json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// 把主窗口导回本地加载页（重启期间显示进度）。
pub fn navigate_to_loader(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let loader = if cfg!(windows) {
            "http://tauri.localhost/index.html"
        } else {
            "tauri://localhost/index.html"
        };
        let _ = w.eval(&format!("location.replace('{loader}')"));
        // 可能在最小化/托盘隐藏期间被调用——先放回渲染再显示窗口
        resume_main_rendering(app);
        let _ = w.show();
    }
}

/// 任务栏进度（D3）：由 status::push_frame 每帧调用。
/// percent=None 且非就绪 → 保持当前；ready → 推满后隐藏；error → 错误红态。
/// 跨平台语义（tauri 内建）：Windows=任务栏进度条，macOS=Dock 图标进度，Linux 按
/// Normal 处理（Indeterminate/Paused/Error 在部分平台降级）——无需平台分支。
pub fn taskbar_progress(app: &tauri::AppHandle, percent: Option<u8>, error: bool, ready: bool) {
    // tauri::runtime 模块是私有的；ProgressBarStatus 经 tauri::window 再导出
    use tauri::window::{ProgressBarState, ProgressBarStatus};
    let Some(w) = app.get_webview_window("main") else { return };
    let state = if ready {
        // 就绪：推满一帧绿色，再隐藏（避免停留在任务栏上的残影）
        let _ = w.set_progress_bar(ProgressBarState {
            status: Some(ProgressBarStatus::Normal),
            progress: Some(100),
        });
        ProgressBarState { status: Some(ProgressBarStatus::None), progress: None }
    } else if error {
        ProgressBarState {
            status: Some(ProgressBarStatus::Error),
            progress: Some(percent.unwrap_or(0) as u64),
        }
    } else {
        match percent {
            Some(p) => ProgressBarState {
                status: Some(ProgressBarStatus::Normal),
                progress: Some(p as u64),
            },
            // 未识别阶段：保持现状（None 状态会隐藏进度条，比闪烁更差）
            None => return,
        }
    };
    let _ = w.set_progress_bar(state);
}

/// `window.open`（新窗口请求）的策略：http(s) 一律转系统浏览器、壳内永不弹新窗。
/// 提取成纯函数便于单测。
/// 为什么必须处理（2026-12-13 真机故障：企业微信授权页永远停在「等待扫码授权」，自动打开
/// 与「打开扫码页面」按钮都无响应）：wry 0.55 的 WebView2 `NewWindowRequested` 在壳没有注册
/// 处理器时默认 `SetHandled(true)`——webview 里所有 `window.open` 被静默拦截。dsh 客户端的
/// `openAuthorizationPage` 恰好就是 `window.open(url, "_blank", "noopener,noreferrer")`，而
/// 服务的授权链接、`dsh web` 的自动打开、一切 target=_blank 的外部链接全走它。此前导航
/// 处理器（on_navigation）只管顶层导航，管不到新窗口。
pub(crate) fn new_window_opens_externally(url: &tauri::Url) -> bool {
    url.scheme() == "http" || url.scheme() == "https"
}

/// 用系统默认程序打开 URL / 路径。
/// Windows 走 rundll32 FileProtocolHandler 而非 cmd /C start：URL 里的 & 裸传给
/// cmd 会被当命令分隔符截断（Rust 只对含空白的参数加引号；remote_account.rs
/// open_browser 同款教训——sso-login 的 &sid= 被截导致登录流程失败）。
pub fn open_external(target: &str) {    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", target]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target);
        c
    };
    let _ = crate::runtime::no_window(&mut cmd).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// window.open（新窗口请求）的策略：http(s) 转系统浏览器，其它一律不给弹。
    /// 2026-12-13 真机：企业微信授权页的 `window.open` 因壳没有注册新窗口处理器被 wry
    /// 静默拦截——授权页自动打开与按钮都无响应。这条测试钉住判定本身。
    #[test]
    fn new_window_policy_sends_http_https_outside() {
        let open = |s: &str| new_window_opens_externally(&s.parse::<tauri::Url>().unwrap());
        assert!(open("https://work.weixin.qq.com/ai/qc/gen?k=1&t=2"), "授权页应转系统浏览器");
        assert!(open("http://127.0.0.1:4418/?token=x"), "http 也转出去（含旧端口失效地址）");
        assert!(!open("tauri://localhost/index.html"), "壳内协议不得弹窗");
        assert!(!open("about:blank"));
        assert!(!open("file:///C:/x/index.html"));
    }

    /// polyfill 的安全属性必须钉死：只补缺（存在原生实现时绝不覆盖）、
    /// 依赖 crypto.getRandomValues 同源随机、实现 UUIDv4 的版本/变体位。
    #[test]
    fn secure_context_shim_only_fills_missing_api() {
        let s = SECURE_CONTEXT_SHIM_JS;
        assert!(s.contains("typeof crypto.randomUUID !== 'function'"), "缺少「仅缺失时定义」守卫");
        assert!(s.contains("typeof crypto.getRandomValues === 'function'"), "缺少随机源可用性守卫");
        assert!(s.contains("crypto.randomUUID = function"), "未定义补缺赋值");
        assert!(s.contains("| 0x40") && s.contains("| 0x80"), "缺少 UUIDv4 版本/变体位");
        // 整体 try/catch 包裹：极端环境不抛错
        assert!(s.trim_start().starts_with("(function () {"));
        assert!(s.contains("} catch (e)"));
    }

    #[test]
    fn cookie_domain_of_strips_scheme_path_and_port() {
        assert_eq!(
            cookie_domain_of("http://127.0.0.1:4418/?token=t1").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(cookie_domain_of("http://localhost:3080/").as_deref(), Some("localhost"));
        // 端口缺失（异常形态）也不误吞主机名
        assert_eq!(cookie_domain_of("http://127.0.0.1/").as_deref(), Some("127.0.0.1"));
        assert_eq!(cookie_domain_of("tauri://localhost/index.html"), None);
    }

    #[test]
    fn build_auth_cookie_parses_pair_and_sets_strict_host_only() {
        let url = "http://127.0.0.1:4418/?token=tok";
        let c = build_auth_cookie(url, "dsh-auth-abc=v1.x.y").expect("合法 pair 应构造成功");
        assert_eq!(c.name(), "dsh-auth-abc");
        assert_eq!(c.value(), "v1.x.y");
        assert_eq!(c.path().map(|p| p.to_string()).as_deref(), Some("/"));
        assert_eq!(c.domain().map(|d| d.to_string()).as_deref(), Some("127.0.0.1"));
        assert_eq!(c.http_only(), Some(true));
        // 空段/缺等号 → None（不注入，走 webview 自行换证兜底）
        assert!(build_auth_cookie(url, "novalue").is_none());
        assert!(build_auth_cookie(url, "=v1.x").is_none());
    }

    /// 命令通道 URL 解析：精确 host + 白名单动作；伪装 host/非 http/动作名外一律 None。
    #[test]
    fn desktop_cmd_channel_parses_reserved_host_only() {
        use DesktopCmd::{About, Quit, Settings};
        assert!(matches!(desktop_cmd_of("http://dsh-desktop.invalid/cmd/about"), Some(About)));
        assert!(matches!(
            desktop_cmd_of("http://dsh-desktop.invalid/cmd/settings?x=1#frag"),
            Some(Settings)
        ));
        assert!(matches!(desktop_cmd_of("http://dsh-desktop.invalid/cmd/quit"), Some(Quit)));
        // 动作白名单外
        assert!(desktop_cmd_of("http://dsh-desktop.invalid/cmd/other").is_none());
        // host 伪装 / 非 http / 裸 host
        assert!(desktop_cmd_of("http://evil.invalid/cmd/about").is_none());
        assert!(desktop_cmd_of("http://dsh-desktop.invalid.evil.com/cmd/about").is_none());
        assert!(desktop_cmd_of("https://dsh-desktop.invalid/cmd/about").is_none());
        assert!(desktop_cmd_of("http://dsh-desktop.invalid").is_none());
    }

    /// 顶栏带 v2 契约（macOS 沿用；Windows 已改走 WINDOWS_TITLEBAR_MODE_JS）：
    /// 页面让位（100% 链收缩 + body transform）、decorum 容器反向平移回窗口顶并
    /// 保持最高层。任一断言失败都会让 dsh 右侧栏 dockkit 条带（0.1.5+ 专职占据
    /// 窗口右上角）重新与窗控钮/拖拽层重叠——点「开始」tab 会最小化窗口、点侧栏
    /// 收起会关窗口。设计文档：
    /// docs/plans/2026-09-09-titlebar-right-sidebar-collision-design.md
    #[test]
    fn titlebar_inset_css_reserves_titlebar_band() {
        let s = TITLEBAR_INSET_CSS;
        // 端口守卫必须保留：加载页（tauri.localhost，非 http 或无端口）是空操作
        assert!(
            s.contains("location.protocol !== 'http:' || location.port === ''"),
            "缺少端口守卫"
        );
        // 带高单一来源 + 页面让位：100% 链收缩（不收缩则底部裁切 40px）+ body 下移
        assert!(s.contains("--dsh-titlebar-h:40px"), "缺少带高变量（单一来源）");
        assert!(
            s.contains("html{height:calc(100% - var(--dsh-titlebar-h))"),
            "html 高度未收缩（dsh 是 height:100% 链，不收缩底部会被裁 40px）"
        );
        assert!(
            s.contains("body{margin:0 !important;height:100% !important;transform:translateY(var(--dsh-titlebar-h))}"),
            "body 未整体下移让位"
        );
        // decorum 容器：反向平移回窗口顶 + 最高层 + 按钮贴顶 + app 底色随主题
        assert!(
            s.contains("transform:translateY(calc(0px - var(--dsh-titlebar-h)))"),
            "decorum 容器未反向平移回窗口顶"
        );
        assert!(s.contains("z-index:2147483647"), "decorum 容器未钉在最高层");
        assert!(s.contains("align-items:flex-start !important"), "窗控钮未贴顶（decorum inline 是 end）");
        assert!(
            s.contains("background:var(--dsw-alias-bg-base,#fff)"),
            "顶栏带未垫 app 底色（深浅主题下会是异色空条）"
        );
        // 底部 hairline 分隔线（用户草图）：无分隔线时顶带与页面连成一片，读不出标题栏
        assert!(
            s.contains("border-bottom:1px solid var(--dsw-alias-border-l1,rgba(0,0,0,.08))"),
            "顶栏带缺少底部 hairline 分隔线"
        );
        assert!(
            s.contains("box-sizing:border-box"),
            "分隔线会画到带外（应含在 40px 带内）"
        );
    }

    /// Windows 官方标题栏模式契约（v3）：属性点亮 + decorum 收缩 + 拖拽区 +
    /// 应用/编辑菜单。对应官方 apps/desktop 的 preload-windows.ts / preload-menu.ts。
    #[test]
    fn windows_titlebar_mode_js_lights_official_mode() {
        let s = WINDOWS_TITLEBAR_MODE_JS;
        // 端口守卫必须保留：加载页（tauri.localhost，非 http 或无端口）是空操作
        assert!(
            s.contains("location.protocol !== 'http:' || location.port === ''"),
            "缺少端口守卫"
        );
        // 点亮 dsh 前端自带的 [data-windows-titlebar] 布局（与官方 preload 对齐）
        assert!(
            s.contains("dataset.windowsTitlebar = ''"),
            "未打 data-windows-titlebar 属性"
        );
        assert!(
            s.contains("'--dsh-windows-titlebar-height', '40px'"),
            "缺少标题栏高度变量"
        );
        // decorum 收缩为右上窗控钮：透明底透出页面 sidebar-fill 顶条；hairline 移除
        // （官方模式无分隔线；回退路径的让位带允许 hairline，另有契约测试）
        assert!(
            s.contains("right:0 !important") && s.contains("width:auto !important"),
            "decorum 容器未收缩到右上角（全宽会劫持顶条折叠钮/菜单，v0.1.11 教训）"
        );
        assert!(
            s.contains("background:transparent !important"),
            "decorum 容器未透明（会盖住页面顶条底色）"
        );
        assert!(
            s.contains("border-bottom:none !important"),
            "官方模式 decorum 应无分隔线"
        );
        // 拖拽区：AppFrame 根元素标记 + data-tauri-drag-region（wry 不认 app-region）
        assert!(
            s.contains("data-tauri-drag-region"),
            "缺少拖拽区标记"
        );
        assert!(
            s.contains("--dsh-windows-sidebar-width"),
            "缺少 AppFrame 根元素定位标记（仅标题栏模式下内联存在）"
        );
        // dockkit 停靠面板：padding 模式下 abs top:0 已天然落在顶条下方（padding 盒
        // 语义），官方模式下移量必须为 0——旧的 +40px 是 overlay 时代遗留，在 padding
        // 模式下变成双重偏移（面板恰好多压低一个标题栏高度，且只在插件渲染出 abs
        // 图层的视口宽度下出现 =「偏移随分辨率变化」的根因）。下移量单一来源 dockTop，
        // 回退模式（body transform 让位）才切到带高。
        assert!(
            s.contains("var dockTop = '0px'"),
            "官方模式 dockFix 下移量不是 0（padding 模式下 +40px 是双重偏移）"
        );
        assert!(
            !s.contains("'top', 'var(--dsh-windows-titlebar-height)'"),
            "dockFix 仍在叠加标题栏高度（双重偏移回归）"
        );
        // 应用/编辑菜单：shadow DOM + 保焦点 + 命令通道 + 编辑命令。
        // 命令双通道：IPC 首选（shell_<name>），被拒回退导航通道（保留 .invalid host）
        for needle in [
            "attachShadow",
            "'应用'", "'编辑'", "'关于 DSH Desktop'", "'设置'", "'退出'",
            "'撤销'", "'重做'", "'剪切'", "'复制'", "'粘贴'", "'全选'",
            "'shell_' + name", "dsh-desktop.invalid/cmd/", "sendCmd",
            "document.execCommand", "preventDefault",
        ] {
            assert!(s.contains(needle), "菜单缺少 {needle}");
        }
        // 菜单起始位置跟随前端变量（侧栏收起时官方规则把 48px 改 84px，写死会重叠）
        assert!(
            s.contains("var(--dsh-windows-menu-start,48px)"),
            "菜单 left 未跟随 --dsh-windows-menu-start"
        );
        // 下拉底色 = 官方半透明 token + 毛玻璃（官方菜单靠 backdrop-filter 保证可读）
        assert!(
            s.contains("backdrop-filter:var(--dsw-menu-backdrop-filter"),
            "下拉面板缺少毛玻璃（半透明底会透出页面文字）"
        );
    }

    /// 旧前端回退契约（2026-10-04 远程旧前端实报）：web-frontend@0.1.7-rc.2 的 dist
    /// 无 [data-windows-titlebar] 规则集，壳侧菜单/窗控悬空。判定引擎必须存在三条
    /// 支持信号（样式表规则 / AppFrame 标记 / React 挂载仍无 → 回退）与可逆回退。
    #[test]
    fn windows_titlebar_mode_js_falls_back_for_legacy_frontend() {
        let s = WINDOWS_TITLEBAR_MODE_JS;
        // 支持探测：样式表规则扫描 + AppFrame 内联变量标记 + React 挂载决策点
        assert!(s.contains("cssRules"), "缺少样式表规则扫描（最快的支持信号）");
        assert!(s.contains("data-windows-titlebar"), "缺少样式表规则匹配串");
        assert!(
            s.contains("rootEl.children.length > 0"),
            "缺少 React 挂载决策点（样式提交与标记原子发生，children>0 而无标记 = 不支持）"
        );
        // 回退体：40px 让位带（html 收缩 + body transform，TITLEBAR_INSET_CSS 同款几何）
        assert!(s.contains("dsh-desktop-titlebar-fallback"), "缺少回退样式表 id（防重/可撤销依赖）");
        assert!(s.contains(":root{--dsh-titlebar-h:40px}"), "回退缺少带高单一来源变量");
        assert!(
            s.contains("transform:translateY(var(--dsh-titlebar-h))"),
            "回退缺少 body 让位平移"
        );
        // 回退模式的分隔线：decorum 补 hairline 与拖拽条连成一线（官方模式禁止，见上）
        assert!(
            s.contains("border-bottom:1px solid var(--dsw-alias-border-l1"),
            "回退让位带缺少 hairline（顶带与页面连成一片读不出标题栏，2026-09-09 用户草图）"
        );
        // 拖拽条：属性标记 + 右侧让位窗控角（174px = 3×58 decorum 按钮）
        assert!(
            s.contains("right:174px") && s.contains("data-tauri-drag-region"),
            "回退缺少左侧拖拽条（全宽容器会劫持带内点击，v0.1.11 教训）"
        );
        // 菜单挂带内：body 平移后 fixed top 须反向偏移一个带高
        assert!(
            s.contains("calc(0px - var(--dsh-titlebar-h,0px))"),
            "回退模式菜单/拖拽条未反向偏移进让位带"
        );
        // 可逆：误判自救（回退后探到支持信号即撤销，双态不叠加）
        assert!(s.contains("undoFallback"), "缺少回退撤销路径");
        assert!(
            s.contains("dshTitlebarFallback"),
            "缺少回退态标记（撤销与调试依赖）"
        );
    }

    /// WebKit ES2025 垫片契约（2026-09-11 实机事故）：macOS 15.2 / Safari 18.2 内核
    /// 缺 `Iterator` helpers，dsh 插件 bundle（pdfjs-dist 6.x）顶层特性检测直接
    /// ReferenceError →「Failed to load plugins」。契约：仅缺失时补、原生存在绝不
    /// 覆盖、极端环境不抛错；且必须覆盖 pdf.js 依赖的 `Iterator.prototype.join`。
    #[test]
    fn webkit_es2025_shim_only_fills_missing_and_covers_pdfjs_pattern() {
        let s = WEBKIT_ES2025_SHIM_JS;
        // 仅补缺守卫：原生实现（Safari 18.4+/Chromium 122+）行为不变
        assert!(s.contains("typeof globalThis.Iterator === 'undefined'"), "缺少 Iterator 缺失守卫");
        assert!(s.contains("typeof Math.sumPrecise !== 'function'"), "缺少 Math.sumPrecise 缺失守卫");
        // helper 基本盘 + pdf.js 顶层特性检测依赖的原型方法（join）
        for needle in [
            "Iterator.prototype[Symbol.iterator]",
            "Iterator.from = function",
            "chain('map'",
            "chain('filter'",
            "chain('take'",
            "chain('drop'",
            "chain('flatMap'",
            "terminal('toArray'",
            "terminal('forEach'",
            "terminal('some'",
            "terminal('every'",
            "terminal('find'",
            "terminal('reduce'",
            "terminal('join'",
        ] {
            assert!(s.contains(needle), "垫片缺少 {needle}");
        }
        // 整体 IIFE + try/catch：脚本失败不波及页面自身
        assert!(s.trim_start().starts_with("(function () {"));
        assert!(s.contains("} catch (e)"));
    }

    /// 模式角标挂在 body 下，body 让位后必须反向平移回窗口顶——否则角标叠在
    /// harness 页首行上；与顶栏带契约共用同一变量。
    #[test]
    fn mode_badge_counter_shifts_with_titlebar_band() {
        let s = MODE_BADGE_JS;
        assert!(
            s.contains("translate(-50%,calc(0px - var(--dsh-titlebar-h,0px)))"),
            "角标未随顶栏带反向平移回窗口顶"
        );
        assert!(
            s.contains("location.protocol !== 'http:' || location.port === ''"),
            "缺少端口守卫"
        );
    }

    /// 右侧边栏卡片化契约（2026-09-28）：停靠 pane 补卡片底色与对话区顶对齐、等高。
    /// 适配纪律：dockkit 类名是 CSS Modules 哈希随版本变（dockFix 文档原话），
    /// 壳侧规则只准依赖稳定 data-* 属性与结构关系，禁止出现哈希类名——
    /// 否则 dsh 运行时一更新哈希全变，适配静默失效。
    #[test]
    fn sidebar_card_css_targets_stable_attributes_only() {
        let s = SIDEBAR_CARD_CSS;
        // 端口守卫必须保留：加载页（tauri.localhost，非 http 或无端口）是空操作
        assert!(
            s.contains("location.protocol !== 'http:' || location.port === ''"),
            "缺少端口守卫"
        );
        // 样式表带 id 防重（对页面运行时 DOM 操作免疫，TITLEBAR_INSET_CSS 同款）
        assert!(
            s.contains("dsh-desktop-sidebar-card"),
            "缺少防重 id"
        );
        assert!(
            s.contains("getElementById('dsh-desktop-sidebar-card')"),
            "缺少防重检查"
        );
        // pane 与条带都必须走稳定 data-* 属性选择器
        assert!(
            s.contains("[data-dockkit-pane]"),
            "pane 未用 data-dockkit-pane 属性选择器"
        );
        assert!(
            s.contains("[data-dockkit-strip]"),
            "条带未用 data-dockkit-strip 属性选择器"
        );
        // 内容体用结构关系（pane 直接子元素中非条带者），不依赖哈希
        assert!(
            s.contains("> :not([data-dockkit-strip])"),
            "内容体未用结构关系选择器"
        );
        // 卡片化四要素：底色、圆角、阴影、圆角裁剪（缺一读不出卡片）
        for needle in [
            "var(--dsw-alias-bg-layer-1)",
            "border-radius:12px",
            "var(--dsw-elevation-soft)",
            "overflow:hidden",
        ] {
            assert!(s.contains(needle), "卡片化缺少 {needle}");
        }
        // 构造性对齐（二次修正）：pane 上下零 inset——顶/底与所在列内容盒严丝合缝，
        // 任意分辨率/DPI/窗口尺寸下与对话区顶底对齐，不依赖常量假设
        assert!(
            s.contains("margin:0 12px"),
            "pane 未做上下零 inset（margin:0 12px），对齐仍依赖环境常量"
        );
        // 中央列四角圆角：官方只给左上 16px。实测 AppFrame 五个子元素（含
        // rightbarCol/overlayLayer/handle），按子元素挑中央列不稳定——改在
        // AppFrame 根（稳定内联变量锚点）整体 16px 圆角，frame 自带
        // overflow:hidden 裁出所有外角
        assert!(
            s.contains("[data-windows-titlebar] [style*=\"--dsh-windows-sidebar-width\"]{border-radius:16px !important}"),
            "缺少 AppFrame 根整体圆角规则"
        );
        assert!(
            s.contains("border-radius:16px !important"),
            "中央列圆角未加 important（会被官方规则压回 16px 0 0 0）"
        );
        // 纪律红线：不得出现 CSS Modules 哈希类名（随版本变，写了必失效）
        assert!(!s.contains("_11olo_"), "出现 dockkit 哈希类名（版本一变即失效）");
        assert!(!s.contains("1h7p4") && !s.contains("dhJKeW"), "出现插件哈希类名");
    }
}
