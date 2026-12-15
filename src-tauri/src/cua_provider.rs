//! Windows 电脑操作提供方切换（v0.1.94，2026-12-01；12-02 增加官方 Windows 后端模式）。
//!
//! 背景：cua 组合包在 Windows 上启用的原生提供方 `@deepseek-ai/dsh-cua-windows` 需要
//! `dsh-cua-windows.exe`，而上游从未公开发布过它（2026-12-01 逐项查实）：
//!  - npm 包（0.2.3-alpha.1 → alpha.3）不含 `native/`，上游 README 自述「通过 npm 安装
//!    的包不含 Windows helper，x64 可使用独立 ZIP」；
//!  - 打包该 ZIP 的 workflow（`cua-helper-package-windows.yml`）只产出保留 14 天的 GitHub
//!    Actions 构建产物，不进 npm / release / CDN，且运行记录为 0；
//!  - GitHub release 全部零附件；官方 Windows 桌面程序停在 0.2.2-rc.5，早于该包出现。
//! 开关一打开，插件页就恒为「异常」（后端 ENOENT）；组合包的「系统权限 / 管理可访问的应用」
//! 两个面板恒报 `Service "cuaAccess" is unavailable`——`cuaAccess` 只由平台助手
//! （cua-windows / cua-macos）创建，别的提供方没有。
//!
//! 两条官方路（2026-12-02 用户选定第 2 条；第 1 条保留为可选）：
//!
//! 1. **官方 Cua Driver 提供方** `--cua-provider cua-driver-native`：与 dsh 同版本、同一
//!    发布者的 `@deepseek-ai/dsh-experimental-computer-use-cua-driver-native`，依赖
//!    `@trycua/cua-driver@0.28.0`，Windows 二进制来自官方 npm 包
//!    `@trycua/cua-driver-win32-x64-msvc@0.28.0`（预编译）。电脑操作提供方的注册是独占的：
//!    启用它必须停用 `cua-windows`，并停用只认 `cuaAccess` 的共享权限界面（id `ui-cua`）。
//! 2. **官方 Windows 后端 + 本机 helper** `--cua-provider cua-windows`：上游包 README
//!    「Setup」的第 3 条路——「源码检出 + .NET 10 SDK」。壳按与运行时同版本的官方 tag
//!    （`dsh-v<版本>`）稀疏克隆官方仓库的 `packages/experimental/cua-windows`，用官方包
//!    `scripts.build:native:x64` 的同一条命令（`dotnet publish … --runtime win-x64
//!    --self-contained true -p:EnableWindowsTargeting=true`）产出 helper，整目录放进
//!    `<运行时根>\cache\cua-helper\<dsh 版本>\win-x64\`，再经官方 `helperPath` 配置接入：
//!    覆盖层里给 `cua-windows` 条目加 `config.helperPath`。注意官方 include 插件对补丁
//!    条目是整键覆盖（`config` 不深合并），所以托管块把组合包给该条目的 `config` 子树
//!    （`agentPreset` 等）原样带上、只多一个 `helperPath`（见 helper_spec）。cua-windows、
//!    ui-cua 两个条目保持启用，插件页的两个面板随之可用。上游没改一行，产物也不是壳自造的
//!    ——是官方源码、官方命令、在本机产出的官方件（未签名，与上游 CI 产物同样未签名）。
//!
//! **2026-12-06 复查，dsh 0.2.3-alpha.4 起上游自己补上了这个缺口**（拆 npm 包 + 对照两个
//! tag 的源码）：
//!  - `@deepseek-ai/dsh-cua-windows` 的 npm 包自带 x64 的官方 helper（`native/bin/win-x64/`，
//!    78 个文件：`dsh-cua-windows.exe` + 依赖 DLL + 逐文件哈希的 `cua-helper.json`，未签名），
//!    面向 .NET Framework 4.8（Windows 自带，不再需要 .NET 10 运行时）；
//!  - helper 的管道校验换了做法。原先用 .NET 的 `CurrentUserOnly`，比较两端令牌的默认所有者
//!    ——提权的管理员是 `BUILTIN\Administrators`，不提权的是用户本人，必然不等，所以提权的
//!    dsh 宿主连不上启动器自己经 Explorer 拉起的共享服务（2026-12-02 真机故障，见
//!    cua_shared_service）。现在 `FrameworkIpc.RequireCurrentUser` 比较**用户 SID** 与管道
//!    所有者（服务端把所有者设成用户 SID），提权与否都相等。
//!
//! 所以运行时的包自带 helper 时，「官方 Windows 后端」模式不再构建任何东西、不写 `helperPath`
//! （插件自己找包里的 exe）、也不托管共享桌面服务（官方流程原样走）。托管块只剩条目本身
//! ——带着组合包给的 `config`、保留用户在插件页改过的开关——用来记住「这个 profile 选的是
//! 官方 Windows 后端」。已有的 `helperPath` 块在升级后自动改写：旧 helper 与新插件不是同一个
//! 版本，不能继续指过去；不再被引用的本机构建目录随之清理。包不带 helper 的运行时
//! （0.2.3-alpha.3 及更早）仍走上面的第 2 条路。
//!
//! 本模块不做的事：不改上游代码、不替换上游包里的任何文件、不自动改任何 profile——入口是
//! 托盘菜单与命令行 `--cua-provider <cua-driver-native|cua-windows|upstream-default>`。
//! 组合经 profile 自己的覆盖层 `cordis.patch.yml` 调整（带注释标记的托管块），与用户手改
//! 等效，只是机器代劳并留备份。
//!
//! 插件页的开关会原位改写覆盖层里的 `disabled`（dsh-plugin-manager `writePluginEnabled`：
//! `parseDocument` + `setIn`，注释保留）。启动自检因此**不得**按标准块把 `disabled` 改回去
//! ——2026-12-02 用户手动打开两个条目后被悄悄撤销，即如此。自检只对齐条目结构，用户改过的
//! 开关原样保留并告知后果。
//!
//! 托盘只给两条官方路线（未托管时都列；已走一条时只给另一条；helper 不在位时补「重建」）。
//! `upstream-default` 只留命令行：它通向一个已知不可用的状态，等上游随 npm 包发布后端后
//! 再考虑放进托盘。
//!
//! **2026-12-15（dsh 0.3.0-rc.2）：组合包被上游移除**（`dsh.profile.bundles` 不再能引用它，
//! 运行时树不带；RETIRED_BUNDLES 清单也不含它，上游不会自动清 profile 里的引用）。rc.2 的
//! `cua-windows` 插件 inject `computerUse`（注册器服务 `dsh-computer-use`），组合里没有注册器
//! 它就加载不起来——所以托管块接管组合包当年插入的全部条目（standalone_helper_rows：
//! 注册器 + cua-windows + ui-cua + frame-forwarding + app-cast + cua-animations，win32 适用集；
//! `dsh-cua-macos` 是 darwin 门控且树已不带），并把 profile 清单里的失效引用摘除
//! （prune_profile_bundle）。摘除后该 profile 退出 target_profiles()——托管块自足，不再需要壳
//! 对齐；cua-windows 包仍由运行时树携带（dsh-cua-mcp 依赖它），版本随运行时走。判定
//! 「组合包已移除」要两个证据同时在场（bundle patch 不在位 + 注册器包在位，见 bundle_retired）。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::{install, runtime, status, supervisor};
use tauri::Manager;

/// 官方 Cua Driver 提供方（上游标为实验性），版本与 dsh 运行时一一对应。
const NATIVE_PLUGIN: &str = "@deepseek-ai/dsh-experimental-computer-use-cua-driver-native";
/// cua 组合包：`dsh.profile.bundles` 里选了它的 profile 才涉及切换。
const CUA_BUNDLE: &str = "@deepseek-ai/dsh-cua-bundle";
/// 组合包内的共享权限界面（`@deepseek-ai/dsh-cua` 的客户端）：面板只认平台助手创建的
/// `cuaAccess` 服务，Cua Driver 提供方下恒报错，切换到它时一并停用。
const SHARED_UI_PLUGIN: &str = "@deepseek-ai/dsh-cua";
/// 该条目 id 的已知值。补丁按 id 匹配，上游改名后要对得上，所以实际值从已安装组合包的
/// patch 里读（见 shared_ui_entry_id），读不到才退回这个值。
const SHARED_UI_ENTRY: &str = "ui-cua";
/// 组合包的 Windows 后端条目（helper 模式给它的 config 加 helperPath，其余 config 原样带上）。
const WINDOWS_PLUGIN: &str = "@deepseek-ai/dsh-cua-windows";
/// rc.2 起的电脑操作提供方注册器：组合包删除后，提供方插件（inject `computerUse`）靠它加载。
const COMPUTER_USE_PLUGIN: &str = "@deepseek-ai/dsh-computer-use";
/// 组合包被移除后，托管块按 rc.1 组合包 patch 的 win32 适用集接管这些条目（见
/// standalone_helper_rows）：注册器、ui-cua（提供三个 preference 服务，是 cua-windows /
/// app-cast / cua-animations 的 inject 依赖）、frame-forwarding、app-cast、cua-animations。
/// `dsh-cua-macos` 是 darwin 门控且 rc.2 树已不带，不接管。
/// 上游源码仓库与 helper 所在包：helper 只从这里、按与运行时同版本的 tag 取源。
const UPSTREAM_REPO: &str = "https://github.com/deepseek-ai/deepseek-harness.git";
const UPSTREAM_PACKAGE: &str = "packages/experimental/cua-windows";
/// helper 主程序（官方包 `build:native:x64` 的产物名）。
const HELPER_EXE: &str = "dsh-cua-windows.exe";
/// 改动前备份的 profile 文件（存在才备）。
const BACKUP_FILES: [&str; 4] = [
    "package.json",
    "cordis.patch.yml",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
];
/// 托管块首尾标记。块以一个空行开头、以换行结尾，移除时连同空行一并摘掉，
/// 从而「追加 → 移除」对原文件逐字节还原。
const BEGIN: &str =
    "# >>> dsh-desktop: windows-computer-use begin（本段由 --cua-provider 管理，勿手改）>>>";
const END: &str = "# <<< dsh-desktop: windows-computer-use end <<<";

/// 可切换的电脑操作提供方（命令行 `--cua-provider` 的取值）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    /// 官方 Cua Driver 原生 SDK 提供方（启用它，停用 cua-windows 与共享权限界面）。
    CuaDriverNative,
    /// 官方 Windows 后端 cua-windows：helper 用官方包自带的那份；包不带时才用本机构建的
    /// 官方 helper（`helperPath`）。
    CuaWindows,
    /// 撤掉壳的托管，回到组合包默认的 cua-windows——运行时的包不带 helper 时会报错。
    UpstreamDefault,
}

impl Provider {
    fn parse(spec: &str) -> Option<Self> {
        match spec {
            "cua-driver-native" => Some(Self::CuaDriverNative),
            "cua-windows" => Some(Self::CuaWindows),
            "upstream-default" => Some(Self::UpstreamDefault),
            _ => None,
        }
    }
}

/// 一个 profile 的覆盖层相对电脑操作的状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayMode {
    /// 没有托管块，也没引用官方 Cua Driver 插件：组合包默认的 cua-windows。
    Default,
    /// 托管块：官方 Cua Driver 提供方（停用 cua-windows 与共享权限界面，插入提供方）。
    Driver,
    /// 托管块：官方 Windows 后端（两个条目保持启用）。运行时的包自带 helper 时不写
    /// `helperPath`；包不带时写 `helperPath` 指向本机构建的官方 helper。
    Helper,
    /// 没有托管块但引用了官方 Cua Driver 插件（非本命令写入）——只读不写。
    Unmanaged,
}

/// 一次切换要做的事：目标提供方，以及官方 Windows 后端模式下条目的托管方式（连同条目配置）。
struct Plan {
    provider: Provider,
    helper: Option<HelperSpec>,
}

/* ── 覆盖层托管块（纯函数，便于单测） ── */

/// 文件原有的换行风格，托管块跟随。
fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn block_range(text: &str) -> Option<(usize, usize)> {
    let begin = text.find(BEGIN)?;
    let end = text.find(END).filter(|e| *e > begin)?;
    Some((begin, end + END.len()))
}

/// 两个标记之间的块正文（不含标记，也不含紧跟 BEGIN 的那个换行）。解析、与标准块比较
/// 都用这个形态：标准块自身以条目起头、以换行结尾。
fn block_body(text: &str) -> Option<&str> {
    let (begin, end) = block_range(text)?;
    let body = &text[begin + BEGIN.len()..end - END.len()];
    Some(body.strip_prefix("\r\n").or_else(|| body.strip_prefix('\n')).unwrap_or(body))
}

/// 文件里是否已有托管块（按注释标记识别）。
#[cfg(test)]
fn has_block(text: &str) -> bool {
    block_range(text).is_some()
}

/// 带托管标记的块属于哪种模式。插件页的开关只改 `disabled`，不影响判断。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ManagedKind {
    /// 官方 Cua Driver 提供方（启用它，停用 cua-windows 与共享权限界面）。
    Driver,
    /// 含 `helperPath:`，或含官方 Windows 后端条目本身（运行时的包自带 helper 时不写
    /// `helperPath`，见 HelperSpec）。
    Helper,
    /// 两者都没有（被手改过）：拿不准，自动场合不动它。
    Other,
}

fn managed_kind(body: &str) -> ManagedKind {
    if body.contains(NATIVE_PLUGIN) {
        ManagedKind::Driver
    } else if body.contains("helperPath:") || body.contains(&format!("'{WINDOWS_PLUGIN}'")) {
        ManagedKind::Helper
    } else {
        ManagedKind::Other
    }
}

/// 文件里是否已经引用了官方 Cua Driver 插件——不论是不是本命令写入的。
/// 防重复追加：别的工具改写覆盖层时可能抹掉注释标记，或用户自己手加过条目；
/// 此时再插入一份同 id 条目会让 dsh 加载器因 id 冲突拒绝整层覆盖。
fn references_native_plugin(text: &str) -> bool {
    text.contains(NATIVE_PLUGIN)
}

fn overlay_mode(text: &str) -> OverlayMode {
    match block_body(text).map(managed_kind) {
        Some(ManagedKind::Driver) => OverlayMode::Driver,
        Some(ManagedKind::Helper) => OverlayMode::Helper,
        Some(ManagedKind::Other) | None if references_native_plugin(text) => OverlayMode::Unmanaged,
        Some(ManagedKind::Other) | None => OverlayMode::Default,
    }
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches(|c| c == '\'' || c == '"')
}

/// 已安装组合包自己的 patch（`<dsh>/node_modules/@deepseek-ai/dsh-cua-bundle/cordis.patch.yml`）。
fn installed_bundle_patch() -> Option<String> {
    std::fs::read_to_string(
        runtime::dsh_package_dir()?
            .join("node_modules")
            .join(CUA_BUNDLE)
            .join("cordis.patch.yml"),
    )
    .ok()
}

/// 运行时是否已处于「组合包被上游移除」的世界（dsh 0.3.0-rc.2 起）：组合包 patch 不在位、
/// 而新的注册器包在位。两个证据都要——单测的隔离运行时通常两个都没有，不能算「已移除」；
/// 运行时未就绪（读不到 dsh 包目录）也不算。
fn bundle_retired() -> bool {
    let Some(dir) = runtime::dsh_package_dir() else {
        return false;
    };
    // CUA_BUNDLE / COMPUTER_USE_PLUGIN 自带 `@deepseek-ai/` 前缀，直接拼在包的 node_modules 下
    let modules = dir.join("node_modules");
    !modules.join(CUA_BUNDLE).is_dir() && modules.join(COMPUTER_USE_PLUGIN).is_dir()
}

/// 已安装组合包里挂载共享权限界面的条目 id：在其 patch 里按包名找同一个条目的 `id:`
/// （条目内 `id` 与 `name` 缩进相同，或 `id` 作为首键多出 `- ` 的两格）。找不到是 None——
/// 自动执行的场合据此不动现有块（包名只是别的条目的前缀时也算找不到）。
fn find_shared_ui_entry_id(bundle_patch: &str) -> Option<&str> {
    let mut last_id: Option<(usize, &str)> = None;
    for line in bundle_patch.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim_start();
        let (indent, key_value) = match trimmed.strip_prefix("- ") {
            Some(rest) => (indent + 2, rest),
            None => (indent, trimmed),
        };
        if let Some(v) = key_value.strip_prefix("id:") {
            last_id = Some((indent, unquote(v)));
        } else if let Some(v) = key_value.strip_prefix("name:") {
            if unquote(v) == SHARED_UI_PLUGIN {
                if let Some((id_indent, id)) = last_id {
                    if indent == id_indent || indent == id_indent + 2 {
                        return Some(id);
                    }
                }
            }
        }
    }
    None
}

/// 同上；找不到时退回已知值。用户主动切换、随升级对齐时用——那是明确要写出托管块，
/// 宁可按已知值写。
pub(crate) fn shared_ui_entry_id(bundle_patch: &str) -> &str {
    find_shared_ui_entry_id(bundle_patch).unwrap_or(SHARED_UI_ENTRY)
}

/// YAML 单引号标量（官方覆盖层自己的写法）：反斜杠原样，单引号写成两个。
fn yaml_single_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Cua Driver 托管块正文（不含首尾标记）：停用 cua-windows、停用共享权限界面、插入官方提供方。
fn driver_block(nl: &str, shared_ui_id: &str) -> String {
    format!(
        "- id: cua-windows{nl}  name: '{WINDOWS_PLUGIN}'{nl}  disabled: true{nl}\
         - id: {shared_ui_id}{nl}  name: '{SHARED_UI_PLUGIN}'{nl}  disabled: true{nl}\
         - insert:{nl}    - id: cua-driver-native{nl}      name: '{NATIVE_PLUGIN}'{nl}"
    )
}

/// 写官方 Windows 后端托管块所需的输入：条目的 id 与组合包给它的 `config` 子行（见
/// helper_spec），加上 helper 的接法。
struct HelperSpec {
    /// `Some`：`helperPath` 指向本机构建的官方 helper。`None`：运行时的 npm 包自带官方
    /// helper（0.2.3-alpha.4 起），不写 `helperPath`，插件自己找包里的
    /// `native/bin/win-x64/dsh-cua-windows.exe`。
    helper: Option<PathBuf>,
    id: String,
    /// `  config:` 之下的子行（不含换行，第一层缩进 4 格），不含 helperPath。
    config: Vec<String>,
}

/// 官方 Windows 后端托管块正文（不含首尾标记）：给组合包的 cua-windows 条目写一条覆盖
/// （不停用任何条目）。包不带 helper 的运行时多一个 `config.helperPath`（官方包 README
/// 「Setup」的接法，`helperPath` 须为绝对路径）。
/// 官方 include 插件（`@deepseek-ai/cordis-plugin-include`）对补丁条目是**整键覆盖**：
/// `target[key] = value`，不深合并——块里写了 `config:` 就整个替换组合包那条的 `config`。
/// 所以组合包自己的 `agentPreset` 等（由 dsh-agent-preset 消费的加载器级配置）必须原样带上
/// （`inject` 等块里没写的键不被覆盖，组合包的照旧生效）。ui-cua 保持组合包默认的启用
/// ——cua-windows 起来后 `cuaAccess` 可用，面板不再报错。
fn helper_block(nl: &str, spec: &HelperSpec) -> String {
    let mut out = format!("- id: {}{nl}  name: '{WINDOWS_PLUGIN}'{nl}", spec.id);
    // 组合包没给 config、又不用写 helperPath 时连 `config:` 都不写：写了等于把它改成 null
    if !spec.config.is_empty() || spec.helper.is_some() {
        out.push_str(&format!("  config:{nl}"));
        for line in &spec.config {
            out.push_str(line);
            out.push_str(nl);
        }
        if let Some(helper) = &spec.helper {
            out.push_str(&format!("    helperPath: {}{nl}", yaml_single_quoted(&helper.to_string_lossy())));
        }
    }
    out
}

/// 在 patch 文本里按包名找一个条目（顶层，或像组合包那样嵌在 `- insert:` 下），返回它的
/// id 与 `config:` 之下的子行：内容原样（不含换行），缩进归一成顶层条目的写法（`config`
/// 在 2 格，其下第一层在 4 格）。条目没有 config 时子行为空；config 第一层的 `helperPath`
/// 不算（已是 helper 块的文本里，那正是要重写的键）。
/// 每个 `- ` 行都当候选条目（范围到下一行缩进不大于它的非空行为止），包名相符的取缩进最浅
/// 的一个——真正的条目在 insert 列表的顶层，别的条目 config 里同名的嵌套列表项只会更深。
/// 找不到该包的条目是 None。拿不准是 Err，调用方据此不写：条目没有 id（补丁按 id 找
/// 目标），或 `config` 写成行内流式（`config: { … }`，拆不开，照搬等于整个替换）。
fn entry_config_lines(text: &str, plugin: &str) -> Result<Option<(String, Vec<String>)>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    // (缩进, id, config 子树)；config 为 Err 表示行内写法
    let mut found: Option<(usize, Option<String>, Result<Vec<String>, String>)> = None;
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if !(t == "-" || t.starts_with("- ")) {
            i += 1;
            continue;
        }
        let r = indent_of(lines[i]);
        // 条目范围：到下一行缩进不大于首行的非空行为止（嵌套的条目各自再当候选）
        let mut end = i + 1;
        while end < lines.len() && (lines[end].trim().is_empty() || indent_of(lines[end]) > r) {
            end += 1;
        }
        // 直接键（缩进 r+2；首行 `- ` 之后视作同缩进）：(行号, 内容)
        let mut keys: Vec<(usize, &str)> = Vec::new();
        if t != "-" {
            let first = t["- ".len()..].trim_start();
            if !first.is_empty() {
                keys.push((i, first));
            }
        }
        for (n, l) in lines.iter().enumerate().take(end).skip(i + 1) {
            if !l.trim().is_empty() && indent_of(l) == r + 2 {
                keys.push((n, l.trim_start()));
            }
        }
        let value_of = |key: &str| {
            keys.iter()
                .find_map(|(_, c)| c.split_once(':').filter(|(k, _)| k.trim() == key))
                .map(|(_, v)| v.trim())
        };
        if value_of("name").map(unquote) != Some(plugin) {
            i += 1;
            continue;
        }
        let id = value_of("id").map(unquote).filter(|v| !v.is_empty()).map(str::to_owned);
        let mut config = Ok(Vec::new());
        if let Some(at) = keys.iter().position(|(_, c)| c.starts_with("config:")) {
            let (line, c) = keys[at];
            let inline = c["config:".len()..].trim();
            if inline.is_empty() || matches!(inline, "{}" | "{ }" | "~" | "null") {
                // config 子树：`config:` 行之后、下一个直接键之前、缩进大于 r+2 的行
                let next_key = keys.get(at + 1).map_or(end, |(p, _)| *p);
                for l in lines[line + 1..next_key].iter().filter(|l| !l.trim().is_empty()) {
                    let ind = indent_of(l);
                    let t = l.trim_start();
                    if ind == r + 4 && t.split_once(':').is_some_and(|(k, _)| k.trim() == "helperPath") {
                        continue;
                    }
                    config.as_mut().unwrap().push(format!("{}{t}", " ".repeat(ind - (r + 2) + 2)));
                }
            } else {
                config = Err(format!("组合包里 {plugin} 的 config 是行内写法，拆不开；为了不丢配置没有改动"));
            }
        }
        if found.as_ref().is_none_or(|(depth, _, _)| r < *depth) {
            found = Some((r, id, config));
        }
        i += 1;
    }
    let (_, id, config) = match found {
        Some(found) => found,
        None => return Ok(None),
    };
    let id = id.ok_or_else(|| format!("组合包里 {plugin} 的条目没有 id，补丁无法按 id 找到它"))?;
    Ok(Some((id, config?)))
}

/// 组装官方 Windows 后端托管块的输入。`helper`：`Some` 是本机构建的 helper（写 `helperPath`），
/// `None` 是用运行时包自带的官方 helper（不写）。条目 id 与 `config` 子行以**已安装组合包**为准
/// ——升级后组合包可能改过它们；读不到时退用现有托管块（`existing`，块正文）里的。两处都拿
/// 不准就 Err，调用方什么都不写：块里的 `config` 会整个替换组合包那条的，少了 `agentPreset`
/// 之类就是悄悄改掉上游的加载配置。
fn helper_spec(helper: Option<PathBuf>, existing: Option<&str>) -> Result<HelperSpec, String> {
    let from_bundle = installed_bundle_patch()
        .map(|p| entry_config_lines(&p, WINDOWS_PLUGIN))
        .transpose()?
        .flatten();
    let (id, config) = match from_bundle {
        Some(found) => found,
        None => match existing {
            Some(body) => entry_config_lines(body, WINDOWS_PLUGIN)?.ok_or_else(|| MISSING_ENTRY_CONFIG.to_string())?,
            None => return Err(MISSING_ENTRY_CONFIG.to_string()),
        },
    };
    Ok(HelperSpec { helper, id, config })
}

const MISSING_ENTRY_CONFIG: &str = "读不到已安装 cua 组合包里 dsh-cua-windows 的条目配置，拿不准它的 id 与 config；为了不丢掉组合包的配置没有改动";

/// 在 patch 文本里按包名找一个条目，返回**整条目的文本**（含 `- id:` 行与全部子键），
/// 缩进归一成托管块顶层条目的写法（首行 `- `，子键 2 格）。与 entry_config_lines 同一套
/// 扫描规则（每个 `- ` 行都当候选条目，包名相符的取缩进最浅的）。找不到是 None。
fn entry_text(text: &str, plugin: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let mut found: Option<(usize, Vec<String>)> = None;
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if !(t == "-" || t.starts_with("- ")) {
            i += 1;
            continue;
        }
        let depth = indent_of(lines[i]);
        let mut end = i + 1;
        while end < lines.len() && (lines[end].trim().is_empty() || indent_of(lines[end]) > depth) {
            end += 1;
        }
        // 条目的直接键：首行 `- ` 之后的部分 + 缩进恰好 depth+2 的行。命名判定只看直接键
        // ——像 `- insert:` 这种外层行，其深层子行里可能有 name 相符的条目，整段拿来归一
        // 会把嵌套原样搬进块。
        let mut keys: Vec<&str> = Vec::new();
        let first = t.strip_prefix("- ").unwrap_or(t).trim_start();
        if !first.is_empty() {
            keys.push(first);
        }
        for l in lines[i + 1..end].iter() {
            if !l.trim().is_empty() && indent_of(l) == depth + 2 {
                keys.push(l.trim_start());
            }
        }
        let named = keys
            .iter()
            .any(|c| c.split_once(':').is_some_and(|(k, v)| k.trim() == "name" && unquote(v.trim()) == plugin));
        if named && found.as_ref().is_none_or(|(d, _)| depth < *d) {
            let rows: Vec<String> = lines[i..end]
                .iter()
                .enumerate()
                .map(|(n, l)| {
                    if n == 0 {
                        l.trim_start().to_string()
                    } else if l.trim().is_empty() {
                        String::new()
                    } else {
                        format!("{}{}", " ".repeat(indent_of(l).saturating_sub(depth)), l.trim_start())
                    }
                })
                .collect();
            found = Some((depth, rows));
        }
        i += 1;
    }
    let (_, rows) = found?;
    Some(rows.join("\n"))
}

/// 组合包被移除后（dsh 0.3.0-rc.2 起）托管块的正文：组合包在 rc.1 及更早经 bundle patch
/// 往 profile 插入的条目改由托管块直接携带——rc.2 的 cua-windows 插件 inject
/// `computerUse`，注册器（dsh-computer-use）不在组合里它就加载不起来。
/// `cua-windows` 条目从现有块原样搬（id / inject / 用户改过的 disabled / config 全保留），
/// 没有现有块时按组合包当年的写法兜底；其余条目按组合包 rc.1 的 patch 原样（win32 适用集）。
fn standalone_helper_rows(existing: Option<&str>, nl: &str) -> String {
    let mut cua_windows = existing
        .and_then(|body| entry_text(body, WINDOWS_PLUGIN))
        .unwrap_or_else(|| {
            format!(
                "- id: cua-windows{nl}  name: '{WINDOWS_PLUGIN}'{nl}  inject: [cuaInputPreference]{nl}  config:{nl}    agentPreset: ptc{nl}"
            )
        });
    // bundle 在时 cua-windows 的 `inject` 由组合包那条提供；接管后块就是唯一来源，没有就补上
    // （cuaInputPreference 由 ui-cua 提供，下面一并携带）。
    if !cua_windows.lines().any(|l| l.trim_start().starts_with("inject:")) {
        let mut lines: Vec<String> = cua_windows.split(nl).map(String::from).collect();
        let at = lines
            .iter()
            .position(|l| l.trim_start().starts_with("name:"))
            .map(|i| i + 1)
            .unwrap_or(lines.len());
        lines.insert(at.min(lines.len()), "  inject: [cuaInputPreference]".to_string());
        cua_windows = lines.join(nl);
    }
    if !cua_windows.ends_with(nl) {
        cua_windows.push_str(nl);
    }
    format!(
        "- id: cua-provider-registry{nl}  name: '{COMPUTER_USE_PLUGIN}'{nl}\
         {cua_windows}\
         - id: ui-cua{nl}  name: '{SHARED_UI_PLUGIN}'{nl}\
         - id: frame-forwarding{nl}  name: '@deepseek-ai/dsh-frame-forwarding'{nl}\
         - id: app-cast{nl}  name: '@deepseek-ai/dsh-app-cast'{nl}  inject: [cuaPreviewPreference]{nl}\
         - id: cua-animations{nl}  name: '@deepseek-ai/dsh-cua-animations'{nl}  inject: [cuaAnimationPreference]{nl}"
    )
}

/// profile 现有官方 Windows 后端托管块的正文；不是这个模式是 None。
fn existing_helper_body(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml")).ok()?;
    (overlay_mode(&text) == OverlayMode::Helper).then(|| block_body(&text).unwrap_or_default().to_owned())
}

/// 块里的 `helperPath`（去掉 YAML 引号）；没有是 None（运行时的包自带 helper 时不写它）。
fn block_helper_path(body: &str) -> Option<PathBuf> {
    let line = body.lines().find(|l| l.trim_start().starts_with("helperPath:"))?;
    let v = line.trim_start().strip_prefix("helperPath:")?.trim();
    let inner = if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') { &v[1..v.len() - 1] } else { v };
    Some(PathBuf::from(inner.replace("''", "'")))
}

/// 块里顶层覆盖条目（行首 `- id: x`）的 `disabled:` 字面值。嵌套条目（`- insert:` 下的）
/// 不算：插件页的开关只改顶层条目。
fn top_level_disabled(block: &str) -> Vec<(String, Option<bool>)> {
    let mut rows: Vec<(String, Option<bool>)> = Vec::new();
    let mut current = None;
    for line in block.lines() {
        if let Some(id) = line.strip_prefix("- id:") {
            rows.push((unquote(id).to_string(), None));
            current = Some(rows.len() - 1);
        } else if line.starts_with("- ") {
            current = None;
        } else if let (Some(i), Some(v)) = (current, line.trim_start().strip_prefix("disabled:")) {
            match v.trim() {
                "true" => rows[i].1 = Some(true),
                "false" => rows[i].1 = Some(false),
                _ => {}
            }
        }
    }
    rows
}

/// 把用户在插件页改过的开关（顶层条目的 `disabled:` 字面值）带进新块，其余以新块为准。
/// 启动自检若直接按标准块覆盖，等于不声不响地撤销用户的手动操作（2026-12-02 用户手动
/// 打开两个条目后即如此）。只带 `disabled`：条目 id、包名、config 都以新块为准——
/// 那些是结构，改错了组合就加载不起来；`disabled` 是用户的取舍，后果由告知承担。
/// 新块里没有 `disabled` 行的条目（helper 块的 cua-windows）而用户设过，就在条目末尾补一行。
fn carry_user_toggles(existing: &str, canonical: &str) -> String {
    /// 顶层条目结束：它没有 `disabled` 行而用户设过，就补一行。
    fn close_row(out: &mut Vec<String>, user: &[(String, Option<bool>)], id: Option<&str>, emitted: bool) {
        if emitted {
            return;
        }
        if let Some(id) = id {
            if let Some((_, Some(flag))) = user.iter().find(|(u, _)| u == id) {
                out.push(format!("  disabled: {flag}"));
            }
        }
    }
    let user = top_level_disabled(existing);
    let nl = newline_of(canonical);
    let mut lines: Vec<&str> = canonical.split(nl).collect();
    let trailing_newline = lines.last().is_some_and(|l| l.is_empty());
    if trailing_newline {
        lines.pop();
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 1);
    let mut current: Option<String> = None;
    let mut emitted = false;
    for line in lines {
        if let Some(id) = line.strip_prefix("- id:") {
            close_row(&mut out, &user, current.as_deref(), emitted);
            current = Some(unquote(id).to_string());
            emitted = false;
            out.push(line.to_string());
        } else if line.starts_with("- ") {
            close_row(&mut out, &user, current.as_deref(), emitted);
            current = None;
            emitted = false;
            out.push(line.to_string());
        } else {
            let mut replaced = line.to_string();
            if let Some(id) = current.as_deref() {
                if let Some(rest) = line.trim_start().strip_prefix("disabled:") {
                    let literal = rest.trim();
                    if literal == "true" || literal == "false" {
                        emitted = true;
                        if let Some((_, Some(flag))) = user.iter().find(|(u, _)| u == id) {
                            let indent = &line[..line.len() - line.trim_start().len()];
                            replaced = format!("{indent}disabled: {flag}");
                        }
                    }
                }
            }
            out.push(replaced);
        }
    }
    close_row(&mut out, &user, current.as_deref(), emitted);
    if trailing_newline {
        out.push(String::new());
    }
    out.join(nl)
}

/// 追加 / 原位替换托管块，正文由调用方给；文件其余内容逐字节不动。
/// 文件没有托管标记、却已引用官方 Cua Driver 插件（非本命令写入）时原样返回——
/// 再追加一份同 id 的 insert 条目会让 dsh 加载器拒绝整层覆盖。
fn upsert_with(text: &str, body: &str) -> String {
    if block_range(text).is_none() && references_native_plugin(text) {
        return text.to_string();
    }
    let nl = newline_of(text);
    match block_range(text) {
        Some((begin, end)) => {
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..begin]);
            out.push_str(BEGIN);
            out.push_str(nl);
            out.push_str(body);
            out.push_str(END);
            out.push_str(&text[end..]);
            out
        }
        None => {
            let mut out = text.to_string();
            if !out.is_empty() && !out.ends_with(nl) {
                out.push_str(nl);
            }
            // 以空行与用户内容隔开
            out.push_str(nl);
            out.push_str(BEGIN);
            out.push_str(nl);
            out.push_str(body);
            out.push_str(END);
            out.push_str(nl);
            out
        }
    }
}

/// 追加 Cua Driver 托管块；已有标记则原位替换；已被引用但无标记（非本命令写入）则原样返回。
/// `shared_ui_id` 见 shared_ui_entry_id。
pub(crate) fn upsert_block(text: &str, shared_ui_id: &str) -> String {
    upsert_with(text, &driver_block(newline_of(text), shared_ui_id))
}

/// 追加 helper 托管块；已有标记则原位替换。只在原块也是 helper 块时把用户在插件页改过的
/// 开关带过去（比如用户自己关掉了 cua-windows——那是用户的取舍，不替他打开）。从 Cua
/// Driver 块换过来时不带：那边 cua-windows 的 `disabled: true` 是那种模式的标准写法，
/// 带进 helper 块等于把要启用的后端关掉。`spec` 见 helper_spec。
fn upsert_helper_block(text: &str, spec: &HelperSpec) -> String {
    let existing = block_body(text).filter(|body| managed_kind(body) == ManagedKind::Helper);
    // 组合包被上游移除的世界（rc.2 起）：块里必须携带组合包当年的全部条目（注册器最要紧
    // ——cua-windows inject `computerUse`，没有注册器加载不起来），不再只是 cua-windows 一条。
    let canonical = if bundle_retired() {
        standalone_helper_rows(existing.as_deref(), newline_of(text))
    } else {
        helper_block(newline_of(text), spec)
    };
    match existing {
        Some(body) => upsert_with(text, &carry_user_toggles(&body, &canonical)),
        None => upsert_with(text, &canonical),
    }
}

/// 移除托管块；不存在则原样返回。
pub(crate) fn remove_block(text: &str) -> String {
    let Some((begin, end)) = block_range(text) else {
        return text.to_string();
    };
    let nl = newline_of(text);
    let mut start = begin;
    // 只摘托管块自带的那个分隔空行：它前面是行尾换行（原文件以换行结尾，可逐字节还原），
    // 或者它前面什么都没有（空文件）时才摘，避免吃掉用户内容所需的行尾
    let separator = start - nl.len();
    if text[..start].ends_with(&format!("{nl}{nl}")) || separator == 0 {
        start = separator;
    }
    let mut end = end;
    if text[end..].starts_with(nl) {
        end += nl.len();
    }
    format!("{}{}", &text[..start], &text[end..])
}

/* ── profile 选择 ── */

fn profile_has_cua_bundle(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            let bundles = v.get("dsh")?.get("profile")?.get("bundles")?.as_array()?;
            Some(bundles.iter().any(|b| b.as_str() == Some(CUA_BUNDLE)))
        })
        .unwrap_or(false)
}

/// `profiles_root` 下选了 cua 组合包的 profile 名（按名排序）。
pub(crate) fn target_profiles_under(profiles_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(profiles_root) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir() && profile_has_cua_bundle(&e.path()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// profile 的依赖表里是否列有 `pkg`（还原时据此决定要不要跑官方卸载命令）。
fn profile_dep_has(dir: &Path, pkg: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("dependencies")?.get(pkg).cloned())
        .is_some()
}

/// 从 profile 清单的 `dsh.profile.bundles` 里摘除指定的组合包引用（rc.2 起上游不再携带
/// cua 组合包；引用留着的话，每次启动都报 `skipping profile bundle`）。其余字段与排版
/// 无关的键原样保留（JSON 重排无注释可丢）。返回是否写盘。
fn prune_profile_bundle(name: &str, bundle: &str) -> Result<bool, String> {
    let path = profiles_root().join(name).join("package.json");
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("读取失败（{}）：{e}", path.display()))?;
    let mut manifest: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析失败（{}）：{e}", path.display()))?;
    let Some(bundles) = manifest
        .get_mut("dsh")
        .and_then(|d| d.get_mut("profile"))
        .and_then(|p| p.get_mut("bundles"))
        .and_then(|b| b.as_array_mut())
    else {
        return Ok(false);
    };
    let before = bundles.len();
    bundles.retain(|b| b.as_str() != Some(bundle));
    if bundles.len() == before {
        return Ok(false);
    }
    let mut next = serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化失败：{e}"))?;
    next.push('\n');
    runtime::write_atomic(&path, next.as_bytes())
        .map(|_| true)
        .map_err(|e| format!("写入失败（{}）：{e}", path.display()))
}

fn target_profiles() -> Vec<String> {
    target_profiles_under(&install::dsh_home().join("profiles"))
}

/// 是否有 profile 已经由壳托管了电脑操作（Cua Driver 提供方或官方 Windows 后端），或手配了
/// `helperPath`——这些机器不再提示「后端缺失」。
pub fn any_profile_managed() -> bool {
    target_profiles().iter().any(|name| {
        std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml"))
            .map(|t| overlay_mode(&t) != OverlayMode::Default || t.contains("helperPath:"))
            .unwrap_or(false)
    })
}

/// 是否有 profile 启用了电脑操作组合包（没启用的机器与后端缺失无关，不该被打扰）。
pub fn any_profile_targeted() -> bool {
    !target_profiles().is_empty()
}

fn profile_mode(name: &str) -> OverlayMode {
    std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml"))
        .map(|t| overlay_mode(&t))
        .unwrap_or(OverlayMode::Default)
}

/// 托盘用的当前状态（跨 profile 汇总）：None = 没有 profile 启用电脑操作组合包。
/// 各 profile 模式不同时按 Driver > Helper > Unmanaged > Default 取一个。
pub fn current_mode() -> Option<OverlayMode> {
    let profiles = target_profiles();
    if profiles.is_empty() {
        return None;
    }
    let modes: Vec<OverlayMode> = profiles.iter().map(|n| profile_mode(n)).collect();
    [
        OverlayMode::Driver,
        OverlayMode::Helper,
        OverlayMode::Unmanaged,
        OverlayMode::Default,
    ]
    .into_iter()
    .find(|m| modes.contains(m))
}

/// 官方 Windows 后端模式下，是否有 profile 的托管块落后于现状，托盘据此多给一项修复入口：
///  - 运行时的包自带 helper：块里还留着 `helperPath`（指着本机构建的旧 helper，与新插件不是
///    同一个版本）；
///  - 包不带 helper：`helperPath` 指不到「当前运行时版本且在位」的 helper（升级后重建失败、
///    缓存目录被删）。
pub fn helper_out_of_date() -> bool {
    let bundled = bundled_helper_exe().is_some();
    let current = install::installed_dsh_version().map(|v| helper_exe(&v));
    target_profiles().iter().any(|name| {
        std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml"))
            .ok()
            .and_then(|t| block_body(&t).filter(|b| managed_kind(b) == ManagedKind::Helper).map(str::to_owned))
            .and_then(|b| block_helper_path(&b))
            .is_some_and(|p| match (&current, bundled) {
                // 包自带 helper：旧路径删没删都不该留
                (_, true) => true,
                (Some(current), false) => p != *current || !current.is_file(),
                (None, false) => false,
            })
    })
}

/// 运行时的 npm 包自带的官方 helper（`@deepseek-ai/dsh-cua-windows@0.2.3-alpha.4` 起 x64 包
/// 带它）。查找与插件自己的 `nativeExecutablePath` 一致：包目录下的
/// `native/bin/win-x64/dsh-cua-windows.exe`；包目录按 npm 的两种布局各找一次——嵌套在 dsh
/// 包自己的 node_modules 下（应用自带运行时的形态），或平铺在 `@deepseek-ai` 下。不在位是 None。
pub(crate) fn bundled_helper_exe() -> Option<PathBuf> {
    let package = runtime::dsh_package_dir()?;
    // 平铺的位置是 node_modules/@deepseek-ai/<包>：dsh 包目录往上两级才是 node_modules（2026-12-12
    // 之前只往上了一级，拼出 …/@deepseek-ai/@deepseek-ai/<包>，这一种布局永远找不到）
    let flat = package.parent().and_then(Path::parent).map(|modules| modules.join(WINDOWS_PLUGIN));
    [Some(package.join("node_modules").join(WINDOWS_PLUGIN)), flat]
        .into_iter()
        .flatten()
        .map(|dir| dir.join("native").join("bin").join("win-x64").join(HELPER_EXE))
        .find(|exe| exe.is_file())
}

/// 官方 Windows 后端模式下，各 profile 的 `helperPath` 指到的在位 helper（去重，不分大小写、
/// 不分斜杠方向）。壳托管的共享桌面服务按这份清单对齐（见 cua_shared_service）。运行时的包
/// 自带 helper 时不写 `helperPath`，这份清单为空——那种运行时走官方流程，壳不托管。
pub(crate) fn helper_exes_in_use() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for name in target_profiles() {
        let Ok(text) = std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml")) else {
            continue;
        };
        let Some(body) = block_body(&text).filter(|b| managed_kind(b) == ManagedKind::Helper) else {
            continue;
        };
        let Some(path) = block_helper_path(body).filter(|p| p.is_file()) else {
            continue;
        };
        if !out.iter().any(|p| same_path(p, &path)) {
            out.push(path);
        }
    }
    out
}

/// Windows 路径比较：不分大小写、不分斜杠方向（覆盖层里两种写法都可能出现）。
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    norm(a) == norm(b)
}

/* ── 官方 Windows 后端的 helper ── */

/// helper 的就位位置：`<运行时根>\cache\cua-helper\<dsh 版本>\win-x64\dsh-cua-windows.exe`。
/// 每个运行时版本一份：helper 与插件同仓同 tag，升级后重建新的一份，旧版本不再被任何
/// profile 引用时才清理。目录名不用 install.rs 休眠代码里的 `cache\cua-native`
/// （那是旧版「单文件回填」的位置，语义不同）。
pub fn helper_exe(version: &str) -> PathBuf {
    runtime::runtime_root()
        .join("cache")
        .join("cua-helper")
        .join(version)
        .join("win-x64")
        .join(HELPER_EXE)
}

/// 一条命令的运行器：真实环境是 run_logged（输出落日志、超时击杀整树）；测试换成假件。
type Runner<'a> = &'a dyn Fn(&mut Command, Duration) -> Result<Outcome, String>;

/// 确保 `version` 的 helper 在位：有则直接返回路径；没有就按官方源码构建。
pub fn ensure_helper(version: &str) -> Result<PathBuf, String> {
    ensure_helper_with(version, &run_logged)
}

fn ensure_helper_with(version: &str, run: Runner) -> Result<PathBuf, String> {
    let exe = helper_exe(version);
    if exe.is_file() {
        return Ok(exe);
    }
    build_helper_with(version, run)
}

/// 按官方源码构建 helper（上游包 README「Setup」的第 3 条路）：
///  1. 稀疏克隆官方仓库，tag `dsh-v<version>`，只取 `UPSTREAM_PACKAGE/native`；
///  2. 在包目录执行官方包 `scripts.build:native:x64` 的同一条 `dotnet publish`；
///  3. 产物整目录就位为 `cache\cua-helper\<version>\win-x64`，清理构建目录。
/// 克隆与稀疏检出各要一次网络往返：2026-12-02 实测 `git clone` 偶发
/// `schannel: failed to receive handshake`，同一命令重试即过，所以整段最多试 3 次。
fn build_helper_with(version: &str, run: Runner) -> Result<PathBuf, String> {
    // 进程内一次只构建一份：托盘重复点击会各起一个线程，后到的等先到的就位后直接复用
    static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let exe = helper_exe(version);
    if exe.is_file() {
        return Ok(exe);
    }
    let started = Instant::now();
    let dotnet = find_dotnet_sdk(run)?;
    ensure_git_available(run)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let workspace = runtime::runtime_root()
        .join("cache")
        .join("cua-helper-build")
        .join(format!("{version}-{stamp}"));
    let src = workspace.join("src");
    let out = workspace.join("out");
    let package = src.join(UPSTREAM_PACKAGE);
    let built = (|| -> Result<(), String> {
        std::fs::create_dir_all(&workspace).map_err(|e| format!("构建目录创建失败（{}）：{e}", workspace.display()))?;
        clone_upstream_package(&src, version, run)?;
        let project = package.join("native").join("entry").join("CuaWindows.csproj");
        if !project.is_file() {
            return Err(format!("官方源码里找不到 {}", project.display()));
        }
        // 与官方包 scripts.build:native:x64、以及它启用时自动构建的 argv 逐项一致，只换输出目录
        let mut c = Command::new(&dotnet);
        c.args([
            "publish",
            "native/entry/CuaWindows.csproj",
            "--configuration",
            "Release",
            "--runtime",
            "win-x64",
            "--self-contained",
            "true",
            "--output",
        ])
        .arg(&out)
        .arg("-p:EnableWindowsTargeting=true");
        c.current_dir(&package);
        for (k, v) in [("DOTNET_CLI_TELEMETRY_OPTOUT", "1"), ("DOTNET_NOLOGO", "1"), ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")] {
            c.env(k, v);
        }
        let outcome = run(&mut c, Duration::from_secs(2400))?;
        if !outcome.success {
            return Err(format!(
                "dotnet publish 失败：{}",
                if outcome.stderr_tail.is_empty() { "（无输出，见运行时日志）".to_string() } else { outcome.stderr_tail.clone() }
            ));
        }
        if !out.join(HELPER_EXE).is_file() {
            return Err(format!("dotnet publish 结束了，但产物里没有 {HELPER_EXE}（{}）", out.display()));
        }
        // 先把产物整目录搬去就位，再清构建目录——产物就在构建目录里，顺序反了就是先删后搬
        let final_dir = exe.parent().ok_or("helper 就位路径没有父目录")?;
        // 目标目录在而主程序不在：上一次就位中断的残片（进函数时已确认主程序不在）
        if final_dir.exists() {
            std::fs::remove_dir_all(final_dir).map_err(|e| format!("清理残片失败（{}）：{e}", final_dir.display()))?;
        }
        move_dir(&out, final_dir).map_err(|e| format!("helper 就位失败（→ {}）：{e}", final_dir.display()))?;
        if !exe.is_file() {
            return Err(format!("helper 就位后找不到 {}", exe.display()));
        }
        Ok(())
    })();
    // 构建目录（含约 200MB 中间产物）无论成败都清掉；清不掉只留日志
    if workspace.exists() {
        if let Err(e) = std::fs::remove_dir_all(&workspace) {
            log(&format!("[warn] 构建目录未清理（{}）：{e}，可手动删除", workspace.display()));
        }
    }
    built?;
    log(&format!(
        "helper 已按官方源码构建并就位（tag dsh-v{version}，{} 秒）：{}",
        started.elapsed().as_secs(),
        exe.display()
    ));
    Ok(exe)
}

/// 找 .NET SDK（主版本 ≥ 10：官方 helper 的目标框架是 net10.0）。先用 PATH 上的 `dotnet`
/// （官方包自己的做法），再试官方安装器的固定位置。
fn find_dotnet_sdk(run: Runner) -> Result<PathBuf, String> {
    let mut candidates = vec![PathBuf::from("dotnet")];
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        let fixed = PathBuf::from(program_files).join("dotnet").join(if cfg!(windows) { "dotnet.exe" } else { "dotnet" });
        if !candidates.contains(&fixed) {
            candidates.push(fixed);
        }
    }
    let mut seen = Vec::new();
    for program in candidates {
        let mut c = Command::new(&program);
        c.arg("--list-sdks");
        let found = match run(&mut c, Duration::from_secs(60)) {
            Ok(o) if o.success => sdk_major_at_least_10(&o.stdout),
            Ok(o) => {
                seen.push(format!("{}：退出码非 0 {}", program.display(), non_empty(&o.stderr_tail)));
                false
            }
            Err(e) => {
                seen.push(format!("{}：{e}", program.display()));
                false
            }
        };
        if found {
            return Ok(program);
        }
    }
    Err(format!(
        "没有找到 .NET 10 SDK（官方 helper 的目标框架是 net10.0；已试：{}）。请安装 .NET 10 SDK 后重试\
         （https://dotnet.microsoft.com/download/dotnet/10.0）",
        if seen.is_empty() { "PATH 上的 dotnet".to_string() } else { seen.join("；") }
    ))
}

fn sdk_major_at_least_10(list_sdks: &str) -> bool {
    // 输出每行形如 `10.0.404 [C:\Program Files\dotnet\sdk]`
    list_sdks.lines().any(|line| {
        line.trim()
            .split(['.', ' ', '['])
            .next()
            .and_then(|major| major.parse::<u32>().ok())
            .is_some_and(|major| major >= 10)
    })
}

fn ensure_git_available(run: Runner) -> Result<(), String> {
    let mut c = git_command();
    c.arg("--version");
    match run(&mut c, Duration::from_secs(60)) {
        Ok(o) if o.success => Ok(()),
        Ok(o) => Err(format!("git 不可用：{}", non_empty(&o.stderr_tail))),
        Err(e) => Err(format!("没有找到 git（克隆官方源码需要）：{e}。请安装 Git for Windows 后重试（https://git-scm.com/download/win）")),
    }
}

fn git_command() -> Command {
    let mut c = Command::new("git");
    // 公开仓库，不许弹凭据提示挂住流程
    c.env("GIT_TERMINAL_PROMPT", "0");
    c
}

fn non_empty(s: &str) -> String {
    if s.is_empty() { "（无输出）".to_string() } else { s.to_string() }
}

/// 稀疏克隆官方仓库里的 helper 源码到 `src`（tag `dsh-v<version>`，只取 `UPSTREAM_PACKAGE/native`）。
fn clone_upstream_package(src: &Path, version: &str, run: Runner) -> Result<(), String> {
    const ATTEMPTS: u32 = 3;
    let tag = format!("dsh-v{version}");
    let mut last = String::new();
    let mut cloned = false;
    for attempt in 1..=ATTEMPTS {
        let _ = std::fs::remove_dir_all(src);
        let outcome = (|| -> Result<Outcome, String> {
            let mut c = git_command();
            c.args(["-c", "core.longpaths=true", "clone", "--depth", "1", "--branch", &tag, "--single-branch", "--filter=blob:none", "--sparse", UPSTREAM_REPO])
                .arg(src);
            let o = run(&mut c, Duration::from_secs(900))?;
            if !o.success {
                return Ok(o);
            }
            let mut c = git_command();
            c.arg("-C").arg(src).args(["sparse-checkout", "set", &format!("{UPSTREAM_PACKAGE}/native")]);
            run(&mut c, Duration::from_secs(600))
        })()
        .map_err(|e| format!("{tag} 第 {attempt}/{ATTEMPTS} 次失败：{e}"))?;
        if outcome.success {
            cloned = true;
            break;
        }
        last = format!("git 退出码非 0：{}", non_empty(&outcome.stderr_tail));
        log(&format!("{tag} 第 {attempt}/{ATTEMPTS} 次失败：{last}"));
        std::thread::sleep(Duration::from_secs(5));
    }
    if !cloned {
        return Err(format!("克隆官方仓库失败（{UPSTREAM_REPO}，tag {tag}）：{last}"));
    }
    Ok(())
}

/// 整目录搬家：同卷直接改名；不行（被占用、跨卷）就逐文件复制后删源。
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_dir(from, to)?;
            std::fs::remove_dir_all(from)
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dst = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dst)?;
        } else {
            std::fs::copy(entry.path(), dst)?;
        }
    }
    Ok(())
}

/// 清掉不再被任何 profile 的覆盖层引用的旧版本 helper（每份约 200MB）；当前运行时版本的
/// 那份总是保留。引用判断不分大小写、不分斜杠方向（Windows 路径两种写法都认）。
/// 删不掉（helper 服务还在跑、文件占用）只留日志。
fn prune_helpers(current_version: &str) {
    let root = runtime::runtime_root().join("cache").join("cua-helper");
    // 列举的是版本目录（<版本>\），要保留的也得是版本目录：拿 win-x64 子目录去比永远不等，
    // 当前版本会被当成「旧版本」（只在被覆盖层引用时才侥幸留下）
    let keep_dir = helper_exe(current_version).parent().and_then(|p| p.parent().map(Path::to_path_buf));
    let patches: Vec<String> = std::fs::read_dir(profiles_root())
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| std::fs::read_to_string(e.path().join("cordis.patch.yml")).ok())
                .map(|p| p.replace('\\', "/").to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() || Some(&entry.path()) == keep_dir.as_ref() {
            continue;
        }
        let dir = entry.path().to_string_lossy().to_string();
        if patches.iter().any(|p| p.contains(&dir.replace('\\', "/").to_lowercase())) {
            log(&format!("旧 helper 仍被覆盖层引用，保留：{dir}"));
            continue;
        }
        // 壳托管的共享桌面服务若还跑着这个版本，exe 被占用目录删不掉：先收掉
        crate::cua_shared_service::stop_under(&entry.path());
        match std::fs::remove_dir_all(entry.path()) {
            Ok(()) => log(&format!("已清理不再被引用的旧 helper：{dir}")),
            Err(e) => log(&format!("[warn] 旧 helper 未清理（{dir}）：{e}")),
        }
    }
}

/* ── 官方命令 ── */

fn pump<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    })
}

/// 子进程结果：是否成功、stdout（查 SDK 版本用）、stderr 摘要（进结果文案），以及完整
/// stderr 是否属于「文件访问被拒/被占用」（判定必须看全文，见 install::failure_summary 的说明）。
#[derive(Debug)]
struct Outcome {
    success: bool,
    stdout: String,
    stderr_tail: String,
    access_refused: bool,
}

/// 失败摘要用 install::failure_summary（优先取报错行）。
///
/// 不能只取末尾几行：Node 未捕获异常的要点在首行（`Error: EPERM: operation not
/// permitted, open '…'`），末尾只有 `errno/code/syscall/path`、`}` 和版本号。
/// 2026-12-01 实机因此只看到 `path: … | } | Node.js v24.19.0`，EPERM 字样不在其中。

/// 官方命令是否因「文件访问被拒/被占用」而失败。**必须传完整 stderr**：错误码不一定
/// 落在摘要里。只识别错误码，不猜来源。
///
/// 2026-12-02 查实的规律（见 install::npm_command 注释）：在实测的那台机器上，未提权
/// 运行时应用自带 node.exe 写任何路径都被拒，提权后正常，来源不明。同一上下文里重试
/// 多半还是被拒，留 3 次重试只为排除偶发占用；连续被拒时的出路是提权后重试。
fn is_transient_access_error(stderr: &str) -> bool {
    stderr.contains("EPERM") || stderr.contains("EBUSY")
}

/// 运行一条命令，stdout/stderr 落日志；超过上限整树击杀并报错（不同步无限等待：
/// 环境把子进程挂起有整壳卡死前科，见 web_supports_no_open 注释）。
fn run_logged(c: &mut Command, cap: Duration) -> Result<Outcome, String> {
    let mut log = runtime::open_log_append();
    let mut child = runtime::no_window(c)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("进程启动失败：{e}"))?;
    let streams = [pump(child.stdout.take()), pump(child.stderr.take())];
    let deadline = Instant::now() + cap;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    supervisor::kill_tree(child.id() as u32);
                    let _ = child.wait();
                    return Err(format!("超过 {} 秒未结束，已终止", cap.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                supervisor::kill_tree(child.id() as u32);
                let _ = child.wait();
                return Err(format!("等待进程失败：{e}"));
            }
        }
    };
    let mut collected = [Vec::new(), Vec::new()];
    for (i, stream) in streams.into_iter().enumerate() {
        if let Ok(bytes) = stream.join() {
            if let Some(f) = log.as_mut() {
                let _ = f.write_all(&bytes);
            }
            collected[i] = bytes;
        }
    }
    let stderr = String::from_utf8_lossy(&collected[1]).into_owned();
    Ok(Outcome {
        success: status.success(),
        stdout: String::from_utf8_lossy(&collected[0]).into_owned(),
        // 判定看全文，摘要只负责展示
        access_refused: !status.success() && is_transient_access_error(&stderr),
        stderr_tail: install::failure_summary(&stderr),
    })
}

/// 官方命令：`dsh plugin --profile <name> <add|remove> <pkg>[@<version>]`。
/// 失败文案带 stderr 摘要；文件访问被拒/被占用时最多重试 3 次、间隔 20 秒，连续被拒
/// 则提示改到应用内（托盘菜单）执行。
fn official_plugin_cmd(profile: &str, action: &str, spec: &str) -> Result<(), String> {
    const ATTEMPTS: u32 = 3;
    let mut last = String::new();
    for attempt in 1..=ATTEMPTS {
        let Some(mut c) = install::dsh_cli_command() else {
            return Err("便携运行时未就绪，无法执行 dsh plugin".into());
        };
        c.args(["plugin", "--profile", profile, action, spec]);
        let outcome = run_logged(&mut c, Duration::from_secs(600))?;
        if outcome.success {
            return Ok(());
        }
        last = outcome.stderr_tail;
        log(&format!(
            "{profile}：dsh plugin {action} {spec} 第 {attempt}/{ATTEMPTS} 次失败：{}",
            if last.is_empty() { "（无 stderr 输出）".to_string() } else { last.clone() }
        ));
        if !outcome.access_refused {
            return Err(format!("官方命令失败：{}", if last.is_empty() { "见日志" } else { &last }));
        }
        if attempt < ATTEMPTS {
            std::thread::sleep(Duration::from_secs(20));
        }
    }
    Err(format!(
        "官方命令连续 {ATTEMPTS} 次因文件访问被拒而失败（{last}）。\n\
         应用内的文件写入被系统拒绝。若 DSH Desktop 不是以管理员身份运行的，请提权后\
         用托盘菜单「电脑操作」重试（实机上未提权时被拒、提权后正常；拒绝的来源未查明）"
    ))
}

pub(crate) fn log(msg: &str) {
    if let Some(mut f) = runtime::open_log_append() {
        let _ = writeln!(f, "[cua-provider] {msg}");
    }
}

fn profiles_root() -> PathBuf {
    install::dsh_home().join("profiles")
}

/// 改动前备份各 profile 的清单与覆盖层等文件（存在才备）。
fn backup_profiles(profiles: &[String], stamp: u64) -> Result<PathBuf, String> {
    let dir = runtime::runtime_root()
        .join("cache")
        .join(format!("cua-provider-backup-{stamp}"));
    for name in profiles {
        for file in BACKUP_FILES {
            let src = profiles_root().join(name).join(file);
            if !src.is_file() {
                continue;
            }
            let dst = dir.join(name).join(file);
            let parent = dst.parent().ok_or("备份路径无父目录")?;
            std::fs::create_dir_all(parent).map_err(|e| format!("备份目录创建失败（{}）：{e}", parent.display()))?;
            std::fs::copy(&src, &dst).map_err(|e| format!("备份失败（{}）：{e}", src.display()))?;
        }
    }
    Ok(dir)
}

/// 对单个 profile 执行切换，返回一句结果描述。
fn switch_profile(name: &str, plan: &Plan) -> Result<String, String> {
    let dir = profiles_root().join(name);
    let patch = dir.join("cordis.patch.yml");
    let text = std::fs::read_to_string(&patch).unwrap_or_default();
    let before = overlay_mode(&text);
    let write = |next: String| runtime::write_atomic(&patch, next.as_bytes()).map_err(|e| format!("覆盖层写入失败（{}）：{e}", patch.display()));
    // 卸载官方 Cua Driver 插件，尽力而为：覆盖层已不再引用该包，残留依赖无害。
    let uninstall_native = |notes: &mut Vec<String>| {
        if profile_dep_has(&dir, NATIVE_PLUGIN) {
            match install::ensure_pnpm_available().and_then(|_| official_plugin_cmd(name, "remove", NATIVE_PLUGIN)) {
                Ok(()) => notes.push("官方 Cua Driver 插件已卸载".to_string()),
                Err(e) => {
                    log(&format!("{name}：[warn] 官方卸载命令未完成：{e}"));
                    notes.push(format!("官方卸载命令未完成（依赖仍留在清单里，无害）：{e}"));
                }
            }
        }
    };
    match plan.provider {
        Provider::CuaDriverNative => {
            let version = install::installed_dsh_version()
                .ok_or("读不到已安装的 dsh 版本，无法确定插件版本")?;
            let spec = format!("{NATIVE_PLUGIN}@{version}");
            // 先装后改覆盖层：官方安装失败时不留下一行指向不存在包的配置
            install::ensure_pnpm_available()?;
            official_plugin_cmd(name, "add", &spec)?;
            let next = upsert_block(&text, &installed_shared_ui_id());
            let changed = next != text;
            if changed {
                write(next)?;
            }
            let managed = matches!(before, OverlayMode::Driver | OverlayMode::Helper);
            let msg = match (before, changed) {
                (_, true) if managed => format!("插件已对齐 {spec}，覆盖层托管块已更新"),
                (_, false) if managed => format!("插件已对齐 {spec}，覆盖层无需变更"),
                (OverlayMode::Unmanaged, _) => {
                    // 不追加：重复的同 id 条目会让 dsh 加载器拒绝整层覆盖
                    let msg = format!("已安装 {spec}；覆盖层已有该插件的条目（非本命令写入），未改动");
                    log(&format!("{name}：{msg}"));
                    return Ok(msg);
                }
                _ => format!("已安装 {spec}，覆盖层已追加托管块"),
            };
            log(&format!("{name}：{msg}"));
            Ok(msg)
        }
        Provider::CuaWindows => {
            let spec = plan.helper.as_ref().expect("apply 已保证 helper 与条目配置就位");
            if before == OverlayMode::Unmanaged {
                return Err(
                    "覆盖层里对官方 Cua Driver 插件的引用不是本命令写入的（缺少托管标记），为避免重复插入没有改动；如需启用请手动删除相关条目后重试".into(),
                );
            }
            let next = upsert_helper_block(&text, spec);
            let changed = next != text;
            if changed {
                write(next)?;
            }
            let local = spec.helper.is_some();
            let mut notes = vec![match (before, changed) {
                (OverlayMode::Helper, true) if local => "覆盖层 helperPath 已指向当前运行时的 helper".to_string(),
                (OverlayMode::Helper, true) => "托管块已改为用官方包自带的 helper（不再写 helperPath）".to_string(),
                (OverlayMode::Helper, false) => "托管块已是现状，无需变更".to_string(),
                (OverlayMode::Driver, _) => "托管块已由 Cua Driver 提供方换为官方 Windows 后端：cua-windows 与共享权限界面恢复启用".to_string(),
                _ if local => "覆盖层已写入 helperPath（cua-windows 与共享权限界面保持启用）".to_string(),
                _ => "覆盖层已写入官方 Windows 后端的托管块（cua-windows 与共享权限界面保持启用）".to_string(),
            }];
            uninstall_native(&mut notes);
            log(&format!("{name}：已切换为官方 Windows 后端（{}）", notes.join("；")));
            Ok(notes.join("；"))
        }
        Provider::UpstreamDefault => match before {
            OverlayMode::Default => Ok("未托管，无需还原".to_string()),
            OverlayMode::Unmanaged => Err(
                "覆盖层里对该插件的引用不是本命令写入的（缺少托管标记），为避免误删没有改动；如需还原请手动删除相关条目".into(),
            ),
            OverlayMode::Driver | OverlayMode::Helper => {
                let mut notes = vec!["覆盖层托管块已移除".to_string()];
                write(remove_block(&text))?;
                uninstall_native(&mut notes);
                log(&format!("{name}：已回到组合包默认的 cua-windows（{}）", notes.join("；")));
                Ok(notes.join("；"))
            }
        },
    }
}

/// 停服务前的确认文案（纯函数便于单测）。回去的路必须说清后果：上游没发布 cua-windows
/// 的后端，回去就是不可用，不能让用户以为是「修回去」。
fn confirm_body(provider: Provider) -> String {
    match provider {
        Provider::CuaDriverNative => {
            "将把 Windows 电脑操作切换为官方 Cua Driver 提供方（上游标为实验性，无需编译）。\n\
             组合包自带的「系统权限 / 管理可访问的应用」面板只属于 cua-windows / cua-macos \
             助手，会一并停用（在该提供方下它们只会报错）。\n\
             需要重启服务，会中断正在执行的任务。仍要继续吗？"
                .into()
        }
        Provider::CuaWindows => {
            "将启用官方 Windows 后端（cua-windows）：组合包的「系统权限 / 管理可访问的应用」面板\
             随之可用。若此前切换过官方 Cua Driver 提供方，会卸载它（两者互斥）。\n\
             需要重启服务，会中断正在执行的任务。仍要继续吗？"
                .into()
        }
        Provider::UpstreamDefault => {
            "将撤掉壳对电脑操作的托管，回到组合包默认的 cua-windows。若当前运行时的包没有\
             自带它的后端，回去后电脑操作不可用、插件页会显示异常。\n\
             需要重启服务，会中断正在执行的任务。仍要继续吗？"
                .into()
        }
    }
}

/// 切换 Windows 电脑操作提供方。`restart`：应用运行中调用时停服务、改完再启动；
/// 命令行冷启动（无实例在跑）传 false，只改文件后由调用方退出。
/// 返回给用户的结果文案。
pub fn apply(app: &tauri::AppHandle, spec: &str, restart: bool) -> Result<String, String> {
    let Some(provider) = Provider::parse(spec) else {
        return Err(format!(
            "未知的提供方「{spec}」，可选：cua-driver-native（官方 Cua Driver 提供方）/ cua-windows（官方 Windows 后端）/ upstream-default（撤掉托管，回到组合包默认）"
        ));
    };
    if !cfg!(windows) {
        return Err("电脑操作提供方切换只针对 Windows".into());
    }
    let profiles = target_profiles();
    if profiles.is_empty() {
        return Err("没有 profile 启用「自动电脑操作」组合包，无需切换".into());
    }
    log(&format!("开始：{spec}（profile：{}）", profiles.join("、")));

    // 官方 Windows 后端：条目的托管方式先于一切改动定下来，放在停服务与任务确认之前——拿不准
    // 条目配置、或（包不带 helper 的运行时）构建失败时什么都没动，期间服务照常运行。
    let mut helper = None;
    let mut bundled = false;
    if provider == Provider::CuaWindows {
        // 先确认条目的 id 与配置拿得到（见 helper_spec），再花时间构建：拿不到就什么都没动
        let existing = profiles.iter().find_map(|name| existing_helper_body(name));
        let spec = |helper: Option<PathBuf>| helper_spec(helper, existing.as_deref()).inspect_err(|e| log(&format!("官方 Windows 后端未启用：{e}")));
        match bundled_helper_exe() {
            Some(exe) => {
                // 0.2.3-alpha.4 起 npm 包自带官方 helper：不构建、不写 helperPath（见模块注释）
                bundled = true;
                log(&format!("官方 Windows 后端的 helper 用 npm 包自带的那份：{}", exe.display()));
                helper = Some(spec(None)?);
            }
            None => {
                let version = install::installed_dsh_version()
                    .ok_or("读不到已安装的 dsh 版本，无法确定 helper 的源码版本")?;
                let exe = helper_exe(&version);
                let planned = spec(Some(exe.clone()))?;
                if exe.is_file() {
                    log(&format!("helper 已在位：{}", exe.display()));
                } else {
                    log(&format!("helper 不在位，开始按官方源码构建（tag dsh-v{version}）"));
                    if restart {
                        status::set(app, "正在按官方源码构建官方 Windows 后端的 helper（首次需要几分钟：克隆官方仓库 + dotnet publish）…");
                    }
                }
                ensure_helper(&version).map_err(|e| {
                    log(&format!("helper 未就位：{e}"));
                    if restart {
                        status::set(app, "官方 Windows 后端的 helper 没有构建成功，电脑操作配置未改动（详见通知）");
                    }
                    format!("官方 Windows 后端的 helper 没有就位，电脑操作配置未改动：{e}")
                })?;
                helper = Some(planned);
            }
        }
    }
    let plan = Plan { provider, helper };

    let state: tauri::State<crate::AppState> = app.state();
    let remote = *state.mode.lock().unwrap() == "remote";
    if restart {
        if !supervisor::confirm_before_interrupt(app, &confirm_body(provider)) {
            log("已取消：任务确认未放行");
            return Err("已取消：等待当前任务结束后再试".into());
        }
        status::set(app, "正在切换电脑操作提供方…");
        // 远程模式下本地服务未运行，只改本地 profile（回到本地模式后生效）
        if !remote {
            supervisor::stop_child(app);
            *state.origin.lock().unwrap() = None;
            crate::webview::navigate_to_loader(app);
        }
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = backup_profiles(&profiles, stamp)?;

    let mut ok = Vec::new();
    let mut failed = Vec::new();
    for name in &profiles {
        match switch_profile(name, &plan) {
            Ok(msg) => {
                log(&format!("{name}：{msg}"));
                ok.push(format!("{name}：{msg}"));
            }
            Err(e) => {
                log(&format!("{name}：失败：{e}"));
                failed.push(format!("{name}：{e}"));
            }
        }
    }

    if restart && !remote {
        status::set(app, "正在启动服务…");
        if let Err(e) = supervisor::start_service(app) {
            status::fail(app, &e);
        }
    }
    if failed.is_empty() {
        let (head, tail) = match provider {
            Provider::CuaDriverNative => {
                // 功能验证只能由用户在会话里做：这里直接告诉怎么验，免得只看插件页
                let panels_off = profiles.iter().all(|name| {
                    std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml"))
                        .map(|t| block_disables_shared_ui(&t))
                        .unwrap_or(false)
                });
                // 面板只在托管块里停用；覆盖层非本命令写入的 profile 没动，不能说成已停用
                let how = "。验证：在会话里让模型截一张屏幕图（它使用 cua_driver_native__ 前缀的工具）";
                let tail = if panels_off {
                    format!(
                        "。组合包的「系统权限 / 管理可访问的应用」面板已停用（它们只属于 cua-windows / \
                         cua-macos 助手，在该提供方下只会报错）{how}"
                    )
                } else {
                    how.to_string()
                };
                ("电脑操作提供方已切换为官方 Cua Driver 提供方", tail)
            }
            Provider::CuaWindows => {
                let tail = "。验证：插件页「自动电脑操作」里 cua-windows 与「自动电脑操作服务」(ui-cua) 均显示运行中、\
                            不再报错，组合包页的「系统权限 / 管理可访问的应用」面板可打开；在会话里让模型截一张屏幕图"
                    .to_string();
                if bundled {
                    // npm 包自带 helper：官方流程原样走，壳不插手
                    ("电脑操作已切换为官方 Windows 后端（cua-windows + 官方包自带的 helper）", tail)
                } else {
                    // 包不带 helper 的运行时：提权时官方启动器连不上它自己经 Explorer 拉起的未提权
                    // 共享服务（见 cua_shared_service），由壳托管启动——告诉用户，免得他以为走的
                    // 还是官方那条路
                    let mut tail = tail;
                    if crate::cua_shared_service::shell_is_elevated() {
                        tail.push_str("。本应用以管理员身份运行：官方后端的共享桌面服务改由应用托管启动（日志可见「共享服务已由壳托管启动」）");
                    }
                    ("电脑操作已切换为官方 Windows 后端（cua-windows + 本机 helper）", tail)
                }
            }
            Provider::UpstreamDefault => (
                "已撤掉壳对电脑操作的托管，回到组合包默认的 cua-windows",
                "。当前运行时的 npm 包若没有自带它的后端（0.2.3-alpha.3 及更早），插件页会显示异常（cua-windows 后端\
                 ENOENT、「系统权限 / 管理可访问的应用」面板报 cuaAccess 不可用）。要恢复可用，用托盘菜单「电脑操作：启用\
                 官方 Windows 后端」或「切换到官方 Cua Driver 提供方」"
                    .to_string(),
            ),
        };
        if provider == Provider::CuaWindows {
            if let Some(version) = install::installed_dsh_version() {
                prune_helpers(&version);
            }
        }
        Ok(format!("{head}。{}{tail}。原文件备份在 {}", ok.join("；"), backup.display()))
    } else {
        Err(format!(
            "部分 profile 切换失败：{}。成功的：{}。原文件备份在 {}",
            failed.join("；"),
            if ok.is_empty() { "无".to_string() } else { ok.join("；") },
            backup.display()
        ))
    }
}

/// 已安装组合包里共享权限界面条目的 id（见 shared_ui_entry_id）；读不到组合包时退回已知值。
fn installed_shared_ui_id() -> String {
    installed_bundle_patch()
        .map(|p| shared_ui_entry_id(&p).to_owned())
        .unwrap_or_else(|| SHARED_UI_ENTRY.to_owned())
}

/// 托管块是否停用了共享权限界面。
fn block_disables_shared_ui(text: &str) -> bool {
    block_body(text).is_some_and(|b| b.contains(&format!("'{SHARED_UI_PLUGIN}'")))
}

/// 把一个 profile 已有的 Cua Driver 托管块对齐到当前写法（用户改过的开关保留）。返回是否
/// 写盘：块已是现状就不动文件。只动带托管标记的块——没切换过的 profile 不会经此被写入。
fn align_managed_block(name: &str, shared_ui_id: &str) -> Result<bool, String> {
    let patch = profiles_root().join(name).join("cordis.patch.yml");
    let text = std::fs::read_to_string(&patch)
        .map_err(|e| format!("读取失败（{}）：{e}", patch.display()))?;
    let Some(body) = block_body(&text).filter(|_| overlay_mode(&text) == OverlayMode::Driver) else {
        return Ok(false);
    };
    let next = upsert_with(&text, &carry_user_toggles(body, &driver_block(newline_of(&text), shared_ui_id)));
    if next == text {
        return Ok(false);
    }
    runtime::write_atomic(&patch, next.as_bytes())
        .map(|_| true)
        .map_err(|e| format!("写入失败（{}）：{e}", patch.display()))
}

/// 对齐一个 profile 的托管块并记日志，`context` 说明因何对齐。尽力而为：失败只留日志。
fn align_and_log(name: &str, shared_ui_id: &str, context: &str) {
    match align_managed_block(name, shared_ui_id) {
        Ok(true) => log(&format!("{name}：{context}，覆盖层托管块已对齐到当前写法")),
        Ok(false) => {}
        Err(e) => log(&format!("{name}：[warn] {context}：对齐覆盖层托管块未完成：{e}")),
    }
}

/// 把一个 profile 的官方 Windows 后端托管块按 `helper` 重写：`Some` 时 `helperPath` 指过去，
/// `None` 时不写 `helperPath`（用包自带的官方 helper，块里原有的 `helperPath` 一并去掉）；
/// 条目 id 与 `config` 子行以已安装组合包为准（拿不到时用块里现有的，见 helper_spec；都拿不到
/// 是 Err，不写）。用户在插件页改过的开关保留。返回是否写盘。
fn repoint_helper_block(name: &str, helper: Option<PathBuf>) -> Result<bool, String> {
    let patch = profiles_root().join(name).join("cordis.patch.yml");
    let text = std::fs::read_to_string(&patch)
        .map_err(|e| format!("读取失败（{}）：{e}", patch.display()))?;
    let Some(body) = block_body(&text).filter(|_| overlay_mode(&text) == OverlayMode::Helper) else {
        return Ok(false);
    };
    let spec = helper_spec(helper, Some(body))?;
    let next = upsert_helper_block(&text, &spec);
    if next == text {
        return Ok(false);
    }
    runtime::write_atomic(&patch, next.as_bytes())
        .map(|_| true)
        .map_err(|e| format!("写入失败（{}）：{e}", patch.display()))
}

/// 运行时升级后把电脑操作配置对齐到新的 dsh 版本（只动已托管的 profile；尽力而为，
/// 不阻断升级）：
///  - Cua Driver 提供方：插件版本对齐到新版本；托管块按新装的组合包重新对齐（共享权限界面
///    的条目 id 若被上游改名，旧块会对不上）；
///  - 官方 Windows 后端：新运行时的 npm 包自带 helper（0.2.3-alpha.4 起）时，托管块去掉
///    `helperPath` 改用它——旧 helper 与新插件不是同一个版本，不能继续指过去；本机构建的旧
///    目录不再被引用，随后清理。包不带 helper 时，helper 与插件同仓同 tag，为新版本重建一份
///    并把 `helperPath` 指过去；重建失败时保留旧路径（旧 helper 可能仍可用），通知里说明。
pub fn repin_after_upgrade(app: &tauri::AppHandle, version: &str) {
    let shared_ui_id = installed_shared_ui_id();
    let bundled = bundled_helper_exe();
    // 只在真有 helper 模式的 profile 时才构建
    let mut helper: Option<Result<PathBuf, String>> = None;
    let mut failed = None;
    let mut switched_to_bundled = false;
    for name in target_profiles() {
        match profile_mode(&name) {
            OverlayMode::Default | OverlayMode::Unmanaged => continue,
            OverlayMode::Driver => {
                let spec = format!("{NATIVE_PLUGIN}@{version}");
                let result = install::ensure_pnpm_available().and_then(|_| official_plugin_cmd(&name, "add", &spec));
                match result {
                    Ok(()) => log(&format!("{name}：已随运行时升级对齐 {spec}")),
                    Err(e) => log(&format!("{name}：[warn] 对齐 {spec} 未完成：{e}")),
                }
                align_and_log(&name, &shared_ui_id, "已随运行时升级");
            }
            OverlayMode::Helper if bundled.is_some() => match repoint_helper_block(&name, None) {
                Ok(true) => {
                    log(&format!("{name}：运行时的官方包已自带 helper，托管块改用它，不再写 helperPath"));
                    switched_to_bundled = true;
                }
                Ok(false) => {}
                Err(e) => log(&format!("{name}：[warn] 托管块未改用官方包自带的 helper：{e}")),
            },
            OverlayMode::Helper => {
                let outcome = match &helper {
                    Some(done) => done.clone(),
                    None => {
                        status::set(app, "正在为新运行时版本按官方源码构建官方 Windows 后端的 helper（需要几分钟）…");
                        log(&format!("运行时已升级到 v{version}，开始重建 helper（tag dsh-v{version}）"));
                        let done = ensure_helper(version);
                        if let Err(e) = &done {
                            log(&format!("[warn] v{version} 的 helper 重建失败：{e}"));
                        }
                        helper = Some(done.clone());
                        done
                    }
                };
                match outcome {
                    Ok(exe) => match repoint_helper_block(&name, Some(exe.clone())) {
                        Ok(true) => log(&format!("{name}：helperPath 已随运行时升级指向 {}", exe.display())),
                        Ok(false) => {}
                        Err(e) => log(&format!("{name}：[warn] helperPath 未更新：{e}")),
                    },
                    Err(e) => failed = Some(e),
                }
            }
        }
    }
    if switched_to_bundled {
        crate::notifications::present(
            app,
            "电脑操作：已改用官方包自带的 helper",
            &format!(
                "DSH 运行时已升级到 v{version}，官方包现已自带 Windows 后端的 helper，电脑操作改用它\
                 （不再需要本机构建；旧的那份已不再引用，随之清理）"
            ),
        );
    }
    if let Some(e) = failed {
        crate::notifications::present(
            app,
            "电脑操作：helper 未随运行时重建",
            &format!(
                "DSH 运行时已升级到 v{version}，但官方 Windows 后端的 helper 没有重建成功，电脑操作暂不可用\
                 （覆盖层仍指向旧版本）：{e}。托盘菜单「电脑操作：重建官方 Windows 后端的 helper…」可重试"
            ),
        );
    }
    prune_helpers(version);
}

/// 每轮启动服务前把已托管 profile 的覆盖层对齐（只动带托管标记的 profile，用户在插件页
/// 改过的开关原样保留）：
///  - Cua Driver 块对齐到当前写法（首版块没停用共享权限界面，插件页照旧报
///    `Service "cuaAccess" is unavailable`，这里补上）；
///  - 官方 Windows 后端块：运行时的包自带 helper 时去掉 `helperPath`（旧 helper 与新插件不是
///    同一个版本；升级时没改成的这里补上），不再被引用的本机构建目录随之清理；包不带 helper
///    时 `helperPath` 指到当前运行时版本的 helper（该 helper 在位才改）。两种情况条目 id 与
///    `config` 子行都按已安装组合包对齐（块里的 `config` 整个替换组合包那条的，组合包升级后
///    多出的键得跟上）；包不带 helper 而两头都不在位时只提醒。
/// 返回要告知用户的事项（日志由各处自己留）。读不到已安装组合包、或其 patch 里找不到
/// 共享权限界面时拿不准条目 id，就不动现有块。
pub fn refresh_managed_blocks() -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut notes = Vec::new();
    let shared_ui_id = installed_bundle_patch().and_then(|p| find_shared_ui_entry_id(&p).map(str::to_owned));
    let current_helper = install::installed_dsh_version().map(|v| helper_exe(&v));
    let bundled = bundled_helper_exe();
    let mut switched_to_bundled = false;
    for name in target_profiles() {
        let patch = profiles_root().join(&name).join("cordis.patch.yml");
        let Ok(text) = std::fs::read_to_string(&patch) else {
            continue;
        };
        match overlay_mode(&text) {
            OverlayMode::Default | OverlayMode::Unmanaged => continue,
            OverlayMode::Driver => {
                let Some(body) = block_body(&text) else { continue };
                let Some(shared_ui_id) = &shared_ui_id else {
                    log(&format!(
                        "[cua] 已安装组合包的 patch 里找不到 {SHARED_UI_PLUGIN} 的条目，覆盖层托管块未对齐（{name}）"
                    ));
                    continue;
                };
                let canonical = driver_block(newline_of(&text), shared_ui_id);
                let merged = carry_user_toggles(body, &canonical);
                if merged != canonical {
                    notes.push(format!(
                        "{name}：电脑操作的条目在插件页被手动改过开关，已按你的改动保留。在官方 Cua Driver \
                         提供方下 cua-windows 与「系统权限 / 管理可访问的应用」面板会报错——要用它们，请点\
                         托盘菜单「电脑操作：启用官方 Windows 后端」"
                    ));
                }
                if merged != body {
                    match runtime::write_atomic(&patch, upsert_with(&text, &merged).as_bytes()) {
                        Ok(()) => {
                            // 括号里写实际结果：用户手动开着共享权限界面时不能说成「已停用」
                            let shared_off = top_level_disabled(&merged)
                                .iter()
                                .any(|(id, flag)| id.as_str() == shared_ui_id.as_str() && *flag == Some(true));
                            let outcome = if shared_off { "停用共享权限界面" } else { "你改过的开关保留" };
                            log(&format!("{name}：启动自检，覆盖层托管块已对齐到当前写法（{outcome}）"));
                            notes.push(format!("{name}：覆盖层托管块已对齐到当前写法（{outcome}）"));
                        }
                        Err(e) => log(&format!(
                            "{name}：[warn] 启动自检：对齐覆盖层托管块未完成（{}）：{e}",
                            patch.display()
                        )),
                    }
                }
            }
            OverlayMode::Helper => {
                let Some(body) = block_body(&text) else { continue };
                let retired = bundle_retired();
                // 运行时的包自带官方 helper：块里不该留 helperPath（旧 helper 与新插件不是同一个
                // 版本）。条目配置照常按已安装组合包对齐。组合包被上游移除的世界（rc.2 起）走
                // 同一条路——upsert_helper_block 此时会写「全条目」的托管块（见 standalone_
                // helper_rows），最后把 profile 清单里失效的组合包引用摘掉。
                if bundled.is_some() || retired {
                    let stale = block_helper_path(body).is_some();
                    match repoint_helper_block(&name, None) {
                        Ok(true) => {
                            let what = if retired {
                                log(&format!("{name}：启动自检，托管块已按 rc.2 起的组合包移除写法接管原组合包条目"));
                                "托管块已按组合包移除后的写法接管原组合包条目（注册器、ui-cua 等一并携带）"
                            } else if stale {
                                log(&format!("{name}：启动自检，托管块已改用官方包自带的 helper（不再写 helperPath）"));
                                switched_to_bundled = true;
                                "托管块已改用官方包自带的 helper（不再写 helperPath）"
                            } else {
                                log(&format!("{name}：启动自检，托管块已按已安装组合包对齐 cua-windows 条目的配置"));
                                "托管块已按已安装组合包对齐（cua-windows 条目的配置）"
                            };
                            notes.push(format!("{name}：官方 Windows 后端的{what}"));
                        }
                        Ok(false) => {}
                        Err(e) => {
                            log(&format!("{name}：[warn] 启动自检：对齐托管块未完成：{e}"));
                            notes.push(format!("{name}：官方 Windows 后端的托管块未对齐（电脑操作配置未改动）：{e}"));
                        }
                    }
                    if retired && profile_has_cua_bundle(&profiles_root().join(&name)) {
                        notes.push(format!(
                            "{name}：电脑操作组合包已被上游移除（rc.2 起不再随运行时携带），原组合包的条目已改由托管块携带\
                             （清单里的失效引用随后统一摘除）"
                        ));
                    }
                    continue;
                }
                let Some(path) = block_helper_path(body) else {
                    notes.push(format!("{name}：托管块里读不到 helperPath，电脑操作后端未接入；托盘菜单「电脑操作：启用官方 Windows 后端」可重写"));
                    continue;
                };
                // 目标路径：当前运行时版本的 helper 在位就是它（块指着别处，或指着已不在位的
                // 文件——升级后重建完 / 旧版本被清理 / 配置回滚）；否则是块里现在的路径，只对齐
                // 条目配置。两处都不在位只提醒。
                let current = current_helper.as_deref().filter(|c| c.is_file());
                let target = current.map(Path::to_path_buf).unwrap_or_else(|| path.clone());
                if !target.is_file() {
                    notes.push(format!(
                        "{name}：官方 Windows 后端的 helper 不在位（{}），电脑操作暂不可用。托盘菜单「电脑操作：\
                         重建官方 Windows 后端的 helper…」可恢复",
                        path.display()
                    ));
                    continue;
                }
                let repointed = current.is_some_and(|c| Path::new(&path) != c);
                match repoint_helper_block(&name, Some(target.clone())) {
                    Ok(true) => {
                        let what = if repointed {
                            log(&format!("{name}：启动自检，helperPath 已指向当前运行时的 helper"));
                            format!("helperPath 已指向当前运行时版本（{}）", target.display())
                        } else {
                            log(&format!("{name}：启动自检，托管块已按已安装组合包对齐 cua-windows 条目的配置"));
                            "托管块已按已安装组合包对齐（cua-windows 条目的配置）".to_string()
                        };
                        notes.push(format!("{name}：官方 Windows 后端的{what}"));
                    }
                    Ok(false) => {}
                    Err(e) => {
                        log(&format!("{name}：[warn] 启动自检：对齐 helper 托管块未完成：{e}"));
                        notes.push(format!("{name}：官方 Windows 后端的托管块未对齐（电脑操作配置未改动）：{e}"));
                    }
                }
            }
        }
    }
    // 组合包被上游移除的世界（rc.2 起）：选过它的 profile 的失效引用统一摘除——上游的
    // RETIRED_BUNDLES 不含这个包，不摘的话每次启动都报 `skipping profile bundle`。
    // 托管块的接管在上面各分支里做；这里只管清单，托管与非托管的 profile 都摘。
    if bundle_retired() {
        for name in target_profiles() {
            if !profile_has_cua_bundle(&profiles_root().join(&name)) {
                continue;
            }
            match prune_profile_bundle(&name, CUA_BUNDLE) {
                Ok(true) => {
                    log(&format!(
                        "{name}：上游已移除电脑操作组合包，失效的 bundle 引用已从 profile 清单摘除"
                    ));
                    notes.push(format!(
                        "{name}：电脑操作组合包已被上游移除（rc.2 起不再随运行时携带），profile 清单里失效的 \
                         bundle 引用已摘除"
                    ));
                }
                Ok(false) => {}
                Err(e) => {
                    log(&format!("{name}：[warn] 摘除失效的电脑操作组合包引用未完成：{e}"));
                    notes.push(format!("{name}：电脑操作组合包的失效引用未摘除（不影响其余功能）：{e}"));
                }
            }
        }
    }
    // 有托管块改用了官方包自带的 helper：本机构建的旧目录不再被引用，清掉
    if switched_to_bundled {
        if let Some(version) = install::installed_dsh_version() {
            prune_helpers(&version);
        }
    }
    notes
}

/// 自检并把结果告诉用户。每个进程只通知一次：同一轮运行里服务会多次重启，同一条提示
/// 不必反复弹（日志每次都留）。
pub fn refresh_and_notify(app: &tauri::AppHandle) {
    let notes = refresh_managed_blocks();
    if notes.is_empty() || NOTIFIED.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::notifications::present(app, "电脑操作", &notes.join("\n"));
}

static NOTIFIED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// 仿真实 cordis.patch.yml 的形态：文件头注释 + 按 id 覆盖 + insert 列表 + 尾部条目。
    const USER_PATCH: &str = "# Your patch layer for this dsh profile, applied after every bundle layer:\n\
                              # a top-level YAML array of loader patch entries.\n\
                              - id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: system\n\
                              - insert:\n    - id: preset-architect\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: architect\n\
                              - id: session-log-deepseek\n  name: \"@deepseek-ai/dsh-session-log-deepseek\"\n  config:\n    enabled: false\n";

    /// 已安装组合包的 patch（隔离用例里落盘的假件），与 0.2.3-alpha.4 真实的
    /// `dsh-cua-bundle/cordis.patch.yml` 同形：条目嵌在 `- insert:` 下，cua-windows 条目带
    /// `disabled: !!js …`、`inject`（块里不写它，组合包的照旧生效）与 `config.agentPreset: ptc`，
    /// 共享权限界面条目 id 为 `ui-cua`。
    const BUNDLE_PATCH: &str = "- insert:\n    - id: cua-provider-registry\n      name: '@deepseek-ai/dsh-computer-use'\n    \
                                - id: cua-macos\n      name: '@deepseek-ai/dsh-cua-macos'\n      inject: [cuaInputPreference]\n      disabled: !!js process.platform !== 'darwin'\n    \
                                - id: cua-windows\n      name: '@deepseek-ai/dsh-cua-windows'\n      inject: [cuaInputPreference]\n      disabled: !!js process.platform !== 'win32'\n      config:\n        agentPreset: ptc\n    \
                                - id: ui-cua\n      name: '@deepseek-ai/dsh-cua'\n";

    const VERSION: &str = "0.2.3-alpha.3";

    /// 组合包没给 cua-windows 任何 config 时的托管块输入（本机构建 helper）。
    fn plain_spec(helper: &Path) -> HelperSpec {
        HelperSpec { helper: Some(helper.to_path_buf()), id: "cua-windows".into(), config: Vec::new() }
    }

    /// 与 BUNDLE_PATCH 的 cua-windows 条目一致的托管块输入（id、config 子行同组合包）。
    fn bundle_spec(helper: &Path) -> HelperSpec {
        HelperSpec { helper: Some(helper.to_path_buf()), id: "cua-windows".into(), config: vec!["    agentPreset: ptc".into()] }
    }

    /// 运行时的 npm 包自带 helper 时的托管块输入：不写 helperPath，其余同 bundle_spec。
    fn bundled_spec() -> HelperSpec {
        HelperSpec { helper: None, id: "cua-windows".into(), config: vec!["    agentPreset: ptc".into()] }
    }

    fn helper_patch(helper: &Path) -> String {
        upsert_helper_block(USER_PATCH, &bundle_spec(helper))
    }

    /// 用户在插件页把托管块里的开关都打开后的样子（dsh-plugin-manager 只改 `disabled`）。
    fn toggled(text: &str) -> String {
        text.replace("disabled: true", "disabled: false")
    }

    /// 首版切换写入的托管块（2026-12-02 上午那版：只停用 cua-windows）。
    fn first_release_patch(user: &str) -> String {
        format!(
            "{user}\n{BEGIN}\n\
             - id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: true\n\
             - insert:\n    - id: cua-driver-native\n      name: '{NATIVE_PLUGIN}'\n{END}\n"
        )
    }

    /* ── 纯函数 ── */

    #[test]
    fn upsert_then_remove_restores_original_byte_for_byte() {
        let with_block = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        assert!(has_block(&with_block));
        assert!(with_block.starts_with(USER_PATCH.trim_end_matches('\n')), "用户内容必须原样保留在块之前");
        // 追加块以空行与用户内容隔开
        assert!(with_block[USER_PATCH.len()..].starts_with('\n'));
        assert_eq!(remove_block(&with_block), USER_PATCH);
        // CRLF 文件同样往返，且块跟随原有换行风格
        let crlf = USER_PATCH.replace('\n', "\r\n");
        let with_block = upsert_block(&crlf, SHARED_UI_ENTRY);
        assert!(has_block(&with_block));
        assert!(!with_block.replace("\r\n", "").contains('\n'), "CRLF 文件不得混入裸 LF");
        assert_eq!(remove_block(&with_block), crlf);
    }

    #[test]
    fn upsert_is_idempotent_and_replaces_a_stale_block() {
        let once = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        assert_eq!(upsert_block(&once, SHARED_UI_ENTRY), once, "重复执行不得产生第二个块");
        // 旧块被改动过（例如用户手改了包名）也原位替换，不留残片
        let stale = once.replace("disabled: true", "disabled: false");
        assert_eq!(upsert_block(&stale, SHARED_UI_ENTRY), once);
        assert_eq!(once.matches(BEGIN).count(), 1);
        assert_eq!(once.matches(END).count(), 1);
    }

    /// 托管块停用两样东西：组合包的 cua-windows，和只认 cuaAccess 的共享权限界面
    /// （不停用它，插件页恒报 `Service "cuaAccess" is unavailable`——2026-12-02 真机）。
    /// 首版块（2026-12-02 上午写入用户机器的那版）没有后一条，重跑切换必须原位补上。
    #[test]
    fn block_disables_the_backend_and_the_shared_permission_ui() {
        let once = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        // 只看托管块内部：用户内容里自己也有 `- insert:`
        let block = &once[once.find(BEGIN).unwrap()..];
        let lines: Vec<&str> = block.lines().collect();
        let position = |needle: &str| lines.iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("缺 {needle}"));
        let backend = position("- id: cua-windows");
        let shared = position("- id: ui-cua");
        let insert = position("- insert:");
        assert!(backend < shared && shared < insert, "顺序：停后端 → 停面板 → 插入提供方");
        assert_eq!(lines[backend + 1].trim(), "name: '@deepseek-ai/dsh-cua-windows'");
        assert_eq!(lines[backend + 2].trim(), "disabled: true");
        assert_eq!(lines[shared + 1].trim(), "name: '@deepseek-ai/dsh-cua'");
        assert_eq!(lines[shared + 2].trim(), "disabled: true");
        assert!(lines[insert + 1].contains("id: cua-driver-native"));
        // 条目 id 跟随已安装组合包：传什么用什么
        let renamed = upsert_block(USER_PATCH, "permission-ui");
        assert!(renamed.contains("- id: permission-ui\n  name: '@deepseek-ai/dsh-cua'"));
        assert!(!renamed.contains("- id: ui-cua"));
        // 首版块（无共享面板那一条）重跑后被原位更新，用户内容不动
        let first_release = once.replace("- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  disabled: true\n", "");
        assert!(has_block(&first_release) && !first_release.contains("- id: ui-cua"));
        assert_eq!(upsert_block(&first_release, SHARED_UI_ENTRY), once);
        assert!(block_disables_shared_ui(&once));
        assert!(!block_disables_shared_ui(&first_release));
    }

    /// 共享权限界面的条目 id 从已安装组合包的 patch 里按包名找，上游改名也跟得上；
    /// 嵌在别的条目 config 里的 id 不算；找不到退回已知值。
    #[test]
    fn shared_ui_entry_id_follows_the_installed_bundle() {
        assert_eq!(shared_ui_entry_id(BUNDLE_PATCH), "ui-cua");
        assert_eq!(shared_ui_entry_id(&BUNDLE_PATCH.replace("ui-cua", "permission-ui")), "permission-ui");
        // 双引号、首键换行写法、以及嵌套 id 的干扰
        assert_eq!(shared_ui_entry_id("-\n  id: \"panels\"\n  name: \"@deepseek-ai/dsh-cua\"\n"), "panels");
        assert_eq!(
            shared_ui_entry_id("- insert:\n    - id: other\n      config:\n        id: nested\n      name: '@deepseek-ai/dsh-cua'\n    - id: real\n      name: '@deepseek-ai/dsh-cua'\n"),
            "real",
            "name 与嵌套的 id 缩进对不上，不能认"
        );
        assert_eq!(shared_ui_entry_id("- id: x\n  name: '@deepseek-ai/dsh-cua-macos'\n"), "ui-cua", "包名必须完全相等");
        assert_eq!(find_shared_ui_entry_id("- id: x\n  name: '@deepseek-ai/dsh-cua-windows'\n"), None);
        assert_eq!(shared_ui_entry_id(""), "ui-cua");
    }

    #[test]
    fn upsert_handles_empty_and_unterminated_files() {
        let empty = upsert_block("", SHARED_UI_ENTRY);
        assert!(has_block(&empty));
        assert!(remove_block(&empty).is_empty());
        let unterminated = " - id: ui-theme\n   name: \"x\"";
        let with_block = upsert_block(unterminated, SHARED_UI_ENTRY);
        assert!(with_block.starts_with(" - id: ui-theme\n   name: \"x\"\n\n"), "先补齐行尾再空行隔开");
        assert_eq!(remove_block(&with_block), " - id: ui-theme\n   name: \"x\"\n");
    }

    #[test]
    fn block_is_a_trailing_yaml_comment_delimited_array_continuation() {
        let with_block = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        let block = &with_block[USER_PATCH.len()..];
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], BEGIN);
        assert_eq!(lines.last().copied(), Some(END));
        assert!(block.ends_with('\n'));
        assert!(lines[2..lines.len() - 1].join("\n").contains(NATIVE_PLUGIN));
    }

    /// helper 托管块做一件事：给 cua-windows 条目的 config 加 `helperPath`（官方包 README 的接法）。
    /// 组合包给它的其余 config（`agentPreset`）原样带上——官方 include 整键覆盖 `config`，不带就丢。
    /// 不停用任何条目——ui-cua 保持组合包默认的启用；路径按 YAML 单引号写，反斜杠原样、
    /// 单引号加倍；Cua Driver 块原位换成它、再移除后用户内容逐字节还原；CRLF 跟随。
    #[test]
    fn helper_block_carries_the_bundle_config_and_adds_helper_path() {
        let helper = Path::new(r"C:\Users\lome\AppData\Local\dsh-desktop-app-data\cache\cua-helper\0.2.3-alpha.3\win-x64\dsh-cua-windows.exe");
        let with_block = helper_patch(helper);
        assert_eq!(
            block_body(&with_block).unwrap(),
            concat!(
                "- id: cua-windows\n",
                "  name: '@deepseek-ai/dsh-cua-windows'\n",
                "  config:\n",
                "    agentPreset: ptc\n",
                "    helperPath: 'C:\\Users\\lome\\AppData\\Local\\dsh-desktop-app-data\\cache\\cua-helper\\0.2.3-alpha.3\\win-x64\\dsh-cua-windows.exe'\n",
            )
        );
        // 组合包没给 config：块里就只有 helperPath
        let plain = upsert_helper_block(USER_PATCH, &plain_spec(helper));
        assert_eq!(
            block_body(&plain).unwrap(),
            concat!(
                "- id: cua-windows\n",
                "  name: '@deepseek-ai/dsh-cua-windows'\n",
                "  config:\n",
                "    helperPath: 'C:\\Users\\lome\\AppData\\Local\\dsh-desktop-app-data\\cache\\cua-helper\\0.2.3-alpha.3\\win-x64\\dsh-cua-windows.exe'\n",
            )
        );
        let block = block_body(&with_block).unwrap();
        assert!(!block.contains("disabled"), "helper 块不停用任何条目");
        // 注意 `@deepseek-ai/dsh-cua` 是 `@deepseek-ai/dsh-cua-windows` 的前缀，不能 contains 包名
        assert!(!block.contains(&format!("- id: {SHARED_UI_ENTRY}")), "ui-cua 保持组合包默认");
        assert!(!block.contains(&format!("'{SHARED_UI_PLUGIN}'")));
        assert!(!block.contains(NATIVE_PLUGIN));
        assert_eq!(block_helper_path(block), Some(helper.to_path_buf()), "读回的路径必须与写入的一致");
        assert_eq!(overlay_mode(&with_block), OverlayMode::Helper);
        // Cua Driver 块原位换成 helper 块：块前、块后逐字节不动
        let driver = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        let (b, e) = block_range(&driver).unwrap();
        let switched = upsert_helper_block(&driver, &bundle_spec(helper));
        assert_eq!(switched, with_block, "同一位置换块，结果应与直接追加一致");
        assert!(!block_body(&switched).unwrap().contains("disabled"), "Cua Driver 块里 cua-windows 的 disabled: true 是那种模式的标准写法，不得带进 helper 块把后端关掉");
        // 用户在 Cua Driver 模式下手动打开过两个条目：换到 helper 模式同样是启用，不需要带
        assert_eq!(upsert_helper_block(&toggled(&driver), &bundle_spec(helper)), with_block);
        assert!(switched.starts_with(&driver[..b]) && switched.ends_with(&driver[e..]), "块前、块后逐字节不动");
        assert_eq!(remove_block(&switched), USER_PATCH);
        // 重复执行幂等；路径变了（升级后）原位更新，不留第二块
        assert_eq!(upsert_helper_block(&with_block, &bundle_spec(helper)), with_block);
        let moved = upsert_helper_block(&with_block, &bundle_spec(Path::new(r"D:\h\dsh-cua-windows.exe")));
        assert_eq!(moved.matches(BEGIN).count(), 1);
        assert_eq!(block_helper_path(block_body(&moved).unwrap()), Some(PathBuf::from(r"D:\h\dsh-cua-windows.exe")));
        // 组合包给条目改了配置（升级后多一个键）：以组合包为准，原位跟上
        let grown = HelperSpec { config: vec!["    agentPreset: ptc".into(), "    timeoutMs: 30000".into()], ..bundle_spec(helper) };
        let aligned = upsert_helper_block(&with_block, &grown);
        assert!(
            block_body(&aligned).unwrap().contains("    agentPreset: ptc\n    timeoutMs: 30000\n    helperPath: "),
            "{}",
            block_body(&aligned).unwrap()
        );
        // CRLF 文件：块跟随换行风格，不混入裸 LF
        let crlf = upsert_helper_block(&USER_PATCH.replace('\n', "\r\n"), &bundle_spec(helper));
        assert!(!crlf.replace("\r\n", "").contains('\n'));
        assert_eq!(overlay_mode(&crlf), OverlayMode::Helper);
        assert_eq!(block_helper_path(block_body(&crlf).unwrap()), Some(helper.to_path_buf()));
        // 路径里的单引号按 YAML 规则加倍
        let quoted = Path::new(r"C:\it's\dsh-cua-windows.exe");
        let text = upsert_helper_block(USER_PATCH, &plain_spec(quoted));
        assert!(block_body(&text).unwrap().contains("helperPath: 'C:\\it''s\\dsh-cua-windows.exe'"));
        assert_eq!(block_helper_path(block_body(&text).unwrap()), Some(quoted.to_path_buf()));
        // 用户名带中文：UTF-8 原样，无需转义
        let cjk = Path::new(r"C:\Users\张三\cache\cua-helper\0.2.3-alpha.3\win-x64\dsh-cua-windows.exe");
        assert_eq!(block_helper_path(block_body(&upsert_helper_block(USER_PATCH, &plain_spec(cjk))).unwrap()), Some(cjk.to_path_buf()));
        // helper 目录固定在运行时根的 cache 下、按运行时版本分目录
        let exe = helper_exe(VERSION);
        assert!(exe.to_string_lossy().replace('\\', "/").ends_with("/cache/cua-helper/0.2.3-alpha.3/win-x64/dsh-cua-windows.exe"), "{}", exe.display());
    }

    /// 从 patch 文本里按包名取条目的 id 与 config 子行（官方 include 整键覆盖 config，托管块
    /// 得把组合包那份原样带上）。组合包的条目嵌在 `- insert:` 下（缩进 4），子行缩进归一到
    /// 顶层条目的写法；嵌套更深的保持相对层次；注释与顺序原样。拿不准（行内流式 config、
    /// 条目没有 id）是 Err，且错误信息不回显配置内容。
    #[test]
    fn entry_config_lines_reads_the_bundle_row() {
        let (id, config) = entry_config_lines(BUNDLE_PATCH, WINDOWS_PLUGIN).unwrap().unwrap();
        assert_eq!(id, "cua-windows");
        assert_eq!(config, ["    agentPreset: ptc"], "`disabled: !!js …` 是补丁自己要写的键，不属于 config");
        // 更深的嵌套、注释、多键：原样、保持顺序与相对缩进；config 第一层的 helperPath 不带
        let nested = "- insert:\n    - id: cua-windows\n      name: '@deepseek-ai/dsh-cua-windows'\n      config:\n        agentPreset: ptc\n        # 注释\n        limits:\n          maxSteps: 12\n        helperPath: 'C:\\old\\e.exe'\n        timeoutMs: 30000\n    - id: ui-cua\n      name: '@deepseek-ai/dsh-cua'\n";
        assert_eq!(
            entry_config_lines(nested, WINDOWS_PLUGIN).unwrap().unwrap(),
            (
                "cua-windows".to_string(),
                vec![
                    "    agentPreset: ptc".to_string(),
                    "    # 注释".to_string(),
                    "    limits:".to_string(),
                    "      maxSteps: 12".to_string(),
                    "    timeoutMs: 30000".to_string(),
                ],
            )
        );
        // 包名必须完全相等：dsh-cua / dsh-cua-macos 是别的条目
        assert_eq!(entry_config_lines(BUNDLE_PATCH, SHARED_UI_PLUGIN).unwrap().unwrap(), ("ui-cua".to_string(), Vec::new()));
        assert_eq!(entry_config_lines(BUNDLE_PATCH, "@deepseek-ai/dsh-cua-windows-x").unwrap(), None);
        assert_eq!(entry_config_lines("", WINDOWS_PLUGIN).unwrap(), None);
        assert_eq!(entry_config_lines(USER_PATCH, WINDOWS_PLUGIN).unwrap(), None);
        // 顶层条目、双引号、name 在前 id 在后、id 换行写法都认
        assert_eq!(
            entry_config_lines("- name: \"@deepseek-ai/dsh-cua-windows\"\n  id: win\n  config:\n    agentPreset: ptc\n", WINDOWS_PLUGIN)
                .unwrap()
                .unwrap(),
            ("win".to_string(), vec!["    agentPreset: ptc".to_string()])
        );
        assert_eq!(
            entry_config_lines("-\n  id: win\n  name: '@deepseek-ai/dsh-cua-windows'\n  config: {}\n", WINDOWS_PLUGIN).unwrap().unwrap(),
            ("win".to_string(), Vec::new()),
            "空映射等同没有 config"
        );
        assert_eq!(
            entry_config_lines("- id: win\n  name: '@deepseek-ai/dsh-cua-windows'\n", WINDOWS_PLUGIN).unwrap().unwrap(),
            ("win".to_string(), Vec::new()),
            "没有 config 键"
        );
        // 嵌在别的条目 config 里的包名不算
        assert_eq!(entry_config_lines("- id: x\n  config:\n    name: '@deepseek-ai/dsh-cua-windows'\n", WINDOWS_PLUGIN).unwrap(), None);
        // CRLF 文本：行尾不带 \r
        let crlf = entry_config_lines(&BUNDLE_PATCH.replace('\n', "\r\n"), WINDOWS_PLUGIN).unwrap().unwrap();
        assert_eq!(crlf, ("cua-windows".to_string(), vec!["    agentPreset: ptc".to_string()]));
        // 拿不准是 Err：config 是行内流式写法（拆不开）；条目没有 id（补丁按 id 找目标）
        let err = entry_config_lines("- id: win\n  name: '@deepseek-ai/dsh-cua-windows'\n  config: { agentPreset: ptc }\n", WINDOWS_PLUGIN).unwrap_err();
        assert!(err.contains("行内写法") && !err.contains("agentPreset"), "{err}");
        let err = entry_config_lines("- name: '@deepseek-ai/dsh-cua-windows'\n  config:\n    agentPreset: ptc\n", WINDOWS_PLUGIN).unwrap_err();
        assert!(err.contains("没有 id"), "{err}");
    }

    /// 模式识别看托管块的内容：含官方 Cua Driver 插件名是 Driver，含 helperPath 是 Helper。
    /// 插件页改写过的块（`disabled` 翻转、END 标记前多出空行——2026-12-02 真机文件就是这样）
    /// 不影响判断；没有托管块但引用了官方插件是 Unmanaged；都没有是 Default。
    #[test]
    fn overlay_modes_are_told_apart_and_toggles_do_not_change_them() {
        assert_eq!(overlay_mode(USER_PATCH), OverlayMode::Default);
        assert_eq!(overlay_mode(""), OverlayMode::Default);
        let driver = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        assert_eq!(overlay_mode(&driver), OverlayMode::Driver);
        // 插件页把两个条目都打开了
        assert_eq!(overlay_mode(&toggled(&driver)), OverlayMode::Driver);
        // 插件页重写文件时在块末多出空行（真机文件第 310 行）
        let rewritten = driver.replace(&format!("      name: '{NATIVE_PLUGIN}'\n{END}"), &format!("      name: '{NATIVE_PLUGIN}'\n\n{END}"));
        assert!(rewritten != driver);
        assert_eq!(overlay_mode(&rewritten), OverlayMode::Driver);
        let helper = helper_patch(Path::new(r"C:\h\dsh-cua-windows.exe"));
        assert_eq!(overlay_mode(&helper), OverlayMode::Helper);
        // 插件页开关加在 helper 块的 cua-windows 条目上（setIn 只动 disabled，config 保留）
        let helper_toggled = helper.replace("  config:\n    helperPath:", "  disabled: false\n  config:\n    helperPath:");
        assert_eq!(overlay_mode(&helper_toggled), OverlayMode::Helper);
        let hand_written = format!("{USER_PATCH}- insert:\n    - id: mine\n      name: '{NATIVE_PLUGIN}'\n");
        assert_eq!(overlay_mode(&hand_written), OverlayMode::Unmanaged);
        // 带标记但内容两样都不是（被手改过）：拿不准，不动它
        assert_eq!(overlay_mode(&format!("{USER_PATCH}\n{BEGIN}\n- id: whatever\n{END}\n")), OverlayMode::Default);
        assert_eq!(overlay_mode(&format!("{hand_written}\n{BEGIN}\n- id: whatever\n{END}\n")), OverlayMode::Unmanaged);
    }

    /// 启动自检不得撤销用户在插件页改过的开关（2026-12-02：用户手动打开两个条目后被悄悄关回）。
    /// 只带 `disabled`；条目 id、包名、insert 都以新块为准。块已是标准写法时结果逐字节不变。
    #[test]
    fn carry_user_toggles_keeps_manual_switches_and_fixes_structure() {
        let canonical = driver_block("\n", "ui-cua");
        assert_eq!(carry_user_toggles(&canonical, &canonical), canonical);
        let user = toggled(&canonical);
        assert_eq!(carry_user_toggles(&user, &canonical), user, "用户打开的两个开关要原样保留");
        // 首版块（没有共享界面那一条）被用户打开过 cua-windows：补上缺的那条，保留用户的开关
        let first_release = canonical.replace("- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  disabled: true\n", "");
        let merged = carry_user_toggles(&toggled(&first_release), &canonical);
        assert!(merged.contains("- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  disabled: true"), "缺的条目按标准写法补上：{merged}");
        assert!(merged.contains("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: false"), "用户的开关保留：{merged}");
        // 上游给共享界面条目改了名：旧块里那一行的 id 对不上，按新块为准（旧开关作废）；
        // cua-windows 那一行 id 没变，用户的开关照样保留
        let renamed = driver_block("\n", "permission-ui");
        let expected = renamed.replace(
            "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: true\n",
            "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: false\n",
        );
        assert_eq!(carry_user_toggles(&user, &renamed), expected);
        // CRLF：换行风格不变
        let crlf_canonical = driver_block("\r\n", "ui-cua");
        let crlf_user = toggled(&crlf_canonical);
        assert_eq!(carry_user_toggles(&crlf_user, &crlf_canonical), crlf_user);
        // 插件页重写后多出的空行等排版差异不属于「开关」，以新块为准
        let messy = user.replace("- insert:", "\n- insert:");
        assert_eq!(carry_user_toggles(&messy, &canonical), user, "排版归新块，开关归用户");
        // 嵌套条目（insert 下）的 disabled 不属于顶层开关，不带
        let nested = user.replace("      name: '@deepseek-ai/dsh-experimental-computer-use-cua-driver-native'", "      disabled: false\n      name: '@deepseek-ai/dsh-experimental-computer-use-cua-driver-native'");
        assert_eq!(carry_user_toggles(&nested, &canonical), user);
        // helper 块标准写法里没有 disabled 行；用户自己关掉了 cua-windows → 重指向时在条目末尾补上
        let helper_canonical = helper_block("\n", &bundle_spec(Path::new(r"C:\h\e.exe")));
        assert_eq!(carry_user_toggles(&helper_canonical, &helper_canonical), helper_canonical);
        let user_off = helper_canonical.replace("  config:\n", "  disabled: true\n  config:\n");
        let merged = carry_user_toggles(&user_off, &helper_block("\n", &bundle_spec(Path::new(r"C:\new\e.exe"))));
        assert_eq!(
            merged,
            "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  config:\n    agentPreset: ptc\n    helperPath: 'C:\\new\\e.exe'\n  disabled: true\n"
        );
        // 用户把 cua-windows 打开（disabled: false）而标准块默认就是启用：如实带上，不替用户删
        let user_on = user.replace("- id: ui-cua", "- id: whatever");
        let merged = carry_user_toggles(&user_on, &canonical);
        assert!(merged.contains("  disabled: false\n- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  disabled: true\n"), "{merged}");
    }

    /// 托管块里读不到 helperPath、或块不是 helper 块时不乱认。
    #[test]
    fn block_helper_path_only_reads_helper_blocks() {
        let driver = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        assert_eq!(block_helper_path(block_body(&driver).unwrap()), None);
        assert_eq!(block_helper_path(""), None);
        assert_eq!(
            block_helper_path("- id: cua-windows\n  config:\n    helperPath: 'C:\\x\\dsh-cua-windows.exe'\n"),
            Some(PathBuf::from(r"C:\x\dsh-cua-windows.exe"))
        );
    }

    /// `dotnet --list-sdks` 的输出里要有主版本 ≥ 10 的 SDK（官方 helper 目标框架 net10.0）。
    #[test]
    fn sdk_detection_needs_major_10_or_later() {
        assert!(sdk_major_at_least_10("10.0.404 [C:\\Program Files\\dotnet\\sdk]\n"));
        assert!(sdk_major_at_least_10("8.0.100 [C:\\Program Files\\dotnet\\sdk]\n11.0.0 [C:\\Program Files\\dotnet\\sdk]\n"));
        assert!(!sdk_major_at_least_10("8.0.100 [C:\\Program Files\\dotnet\\sdk]\n9.0.100 [C:\\Program Files\\dotnet\\sdk]\n"));
        assert!(!sdk_major_at_least_10(""));
    }

    #[test]
    fn target_profiles_selects_only_cua_bundle_profiles() {
        let dir = std::env::temp_dir().join(format!("dsh-cua-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mk = |name: &str, bundles: &str| {
            let p = dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("package.json"), format!("{{\"dsh\":{{\"profile\":{{\"bundles\":{bundles}}}}}}}")).unwrap();
        };
        mk("web", "[\"@deepseek-ai/dsh-base\",\"@deepseek-ai/dsh-cua-bundle\"]");
        mk("plain", "[\"@deepseek-ai/dsh-base\"]");
        mk("nomani", "[]");
        let _ = std::fs::create_dir_all(dir.join("broken")).unwrap();
        assert_eq!(target_profiles_under(&dir), vec!["web".to_string()]);
        mk("zzz", "[\"@deepseek-ai/dsh-cua-bundle\"]");
        assert_eq!(target_profiles_under(&dir), vec!["web".to_string(), "zzz".to_string()], "按名排序");
        assert!(target_profiles_under(&dir.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_names_are_strict() {
        assert_eq!(Provider::parse("cua-driver-native"), Some(Provider::CuaDriverNative));
        assert_eq!(Provider::parse("cua-windows"), Some(Provider::CuaWindows));
        assert_eq!(Provider::parse("upstream-default"), Some(Provider::UpstreamDefault));
        assert_eq!(Provider::parse("cua-driver"), None);
        assert_eq!(Provider::parse("restore"), None);
        assert_eq!(Provider::parse(""), None);
    }

    /// 覆盖层已引用官方插件但没有托管标记（别的工具抹掉了注释，或用户手加的条目）：
    /// 不得再追加一份——重复的同 id 条目会让 dsh 加载器拒绝整层覆盖。
    #[test]
    fn never_duplicates_an_unmanaged_reference() {
        let hand_written = format!(
            "{USER_PATCH}- insert:\n    - id: mine\n      name: '{NATIVE_PLUGIN}'\n"
        );
        assert_eq!(overlay_mode(&hand_written), OverlayMode::Unmanaged);
        assert_eq!(upsert_block(&hand_written, SHARED_UI_ENTRY), hand_written, "不得改动非本命令写入的条目");
        assert_eq!(upsert_helper_block(&hand_written, &plain_spec(Path::new(r"C:\h\e.exe"))), hand_written, "helper 块同样不得追加");
        assert!(!has_block(&hand_written));
        assert_eq!(overlay_mode(USER_PATCH), OverlayMode::Default);
        assert_eq!(overlay_mode(&upsert_block(USER_PATCH, SHARED_UI_ENTRY)), OverlayMode::Driver);
    }

    /// 两段文本必须逐字节相等；失败信息只报长度与第一处差异的偏移——真实覆盖层里可能有
    /// 凭据，断言失败时不能把内容打到输出里。
    fn same_bytes(a: &str, b: &str, what: &str) {
        if a == b {
            return;
        }
        let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
        panic!("{what}：不一致（{} 字节 vs {} 字节，第一处差异在第 {at} 字节）", a.len(), b.len());
    }

    /// 对真实覆盖层的副本做往返（默认忽略；设 DSH_TEST_CUA_PATCH 指向 cordis.patch.yml
    /// 的副本路径后 `cargo test -- --ignored` 运行）：① 当前模式下原位对齐 / 重指向；
    /// ② 切到官方 Windows 后端（真机要走的路）——原位换块。两种都要求：块前、块后的
    /// 用户内容逐字节不动，移除块后与「移除旧块」逐字节一致。原文件没有托管块时：追加后
    /// 原内容不动、移除后逐字节还原。结果另存为 `<副本>.with-*` 供人工比对（只在临时目录）。
    #[test]
    #[ignore = "需要 DSH_TEST_CUA_PATCH 指向真实 cordis.patch.yml 的副本路径"]
    fn roundtrip_on_real_patch_copy() {
        let path = std::env::var("DSH_TEST_CUA_PATCH").expect("DSH_TEST_CUA_PATCH");
        let original = std::fs::read_to_string(&path).unwrap();
        let helper = Path::new(r"C:\Users\lome\AppData\Local\dsh-desktop-app-data\cache\cua-helper\0.2.3-alpha.3\win-x64\dsh-cua-windows.exe");
        let check = |processed: &str, what: &str| {
            if let Some((b, e)) = block_range(&original) {
                same_bytes(&processed[..b.min(processed.len())], &original[..b], &format!("{what}：块之前的内容"));
                assert!(processed.ends_with(&original[e..]), "{what}：块之后的内容必须原样保留");
                same_bytes(&remove_block(processed), &remove_block(&original), &format!("{what}：移除块后"));
            } else {
                assert!(processed.len() > original.len(), "{what}：应当多出托管块");
                assert!(processed.starts_with(original.trim_end_matches(['\n', '\r'])), "{what}：原内容必须原样保留");
                same_bytes(&remove_block(processed), &original, &format!("{what}：移除块后"));
            }
        };
        // 与真机切换走同一条路：条目 id 与 config 子行取自已安装组合包（读不到才退用现有块）
        let spec = helper_spec(Some(helper.to_path_buf()), block_body(&original)).expect("读得到已安装组合包里 cua-windows 的条目配置");
        println!("组合包给 cua-windows 的条目：id={}，config 子行 {:?}", spec.id, spec.config);
        let (aligned, what) = if overlay_mode(&original) == OverlayMode::Helper {
            (upsert_helper_block(&original, &spec), "helper 块重指向")
        } else {
            (upsert_block(&original, SHARED_UI_ENTRY), "Cua Driver 块对齐")
        };
        check(&aligned, what);
        assert_eq!(overlay_mode(&original), overlay_mode(&aligned), "模式不变");
        let windows = upsert_helper_block(&original, &spec);
        check(&windows, "切到官方 Windows 后端");
        assert_eq!(overlay_mode(&windows), OverlayMode::Helper);
        assert_eq!(block_helper_path(block_body(&windows).unwrap()), Some(helper.to_path_buf()));
        println!(
            "真实覆盖层往返通过：原 {} 字节（模式 {:?}）→ {what} {} 字节 → 官方 Windows 后端 {} 字节",
            original.len(),
            overlay_mode(&original),
            aligned.len(),
            windows.len()
        );
        // 托管块只有条目 id / 包名 / 组合包给的 config 子行 / helperPath，可以看
        println!("切换后的托管块：\n{}", block_body(&windows).unwrap());
        std::fs::write(format!("{path}.with-aligned"), &aligned).unwrap();
        std::fs::write(format!("{path}.with-windows"), &windows).unwrap();
    }

    /// 还原类文案必须写明后果（运行时的包不带后端时，回去后不可用），不能读起来像「修回去」；
    /// 切换文案要说清插件页的两个面板会被停用，免得用户以为切换「少装了东西」；
    /// 官方 Windows 后端的文案要说清两个面板随之可用、另一个提供方会被卸载，且不承诺「本机构建」
    /// （0.2.3-alpha.4 起 helper 由官方包自带）。
    #[test]
    fn confirm_body_states_consequences() {
        let native = confirm_body(Provider::CuaDriverNative);
        assert!(native.contains("Cua Driver") && native.contains("中断"), "{native}");
        assert!(native.contains("停用") && native.contains("系统权限"), "{native}");
        let windows = confirm_body(Provider::CuaWindows);
        assert!(windows.contains("官方 Windows 后端") && windows.contains("系统权限") && windows.contains("中断"), "{windows}");
        assert!(windows.contains("随之可用") && windows.contains("互斥"), "{windows}");
        assert!(!windows.contains("停用"), "官方 Windows 后端不停用任何条目：{windows}");
        assert!(!windows.contains("本机") && !windows.contains("构建"), "不承诺构建方式：{windows}");
        let back = confirm_body(Provider::UpstreamDefault);
        assert!(back.contains("不可用") && back.contains("中断"), "{back}");
        assert!(back.contains("没有自带"), "回去的路要写清什么时候不可用：{back}");
    }

    /* ── 子进程 ── */

    /// run_logged 超时必须终止整棵进程树并返回错误，而不是无限等待。
    /// isolated_case 把运行时根与日志重定向进临时目录，不碰真实应用数据。
    #[cfg(windows)]
    #[test]
    fn run_logged_times_out_a_hanging_command() {
        let Some(_) = runtime::tests::isolated_case("cua_provider::tests::run_logged_times_out_a_hanging_command", |_| {}) else {
            return;
        };
        let mut c = Command::new("cmd");
        c.args(["/C", "ping -n 60 127.0.0.1"]);
        let started = Instant::now();
        let err = run_logged(&mut c, Duration::from_millis(800)).unwrap_err();
        assert!(err.contains("已终止"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(20), "超时后应及时返回");
    }

    /// 只有「文件访问被拒/被占用」才值得重试，且**必须看完整 stderr**：2026-12-01 实机
    /// 只拿末尾 3 行判定，EPERM 在首行没被看到，重试从未触发。
    #[test]
    fn only_access_errors_are_retried_and_detection_needs_the_full_text() {
        let full = "Error: EPERM: operation not permitted, open 'C:\\x\\package.json.lock'\n\
                    \x20   at Object.writeFileSync (node:fs)\n  errno: -4048,\n  code: 'EPERM',\n\
                    \x20 syscall: 'open',\n  path: 'C:\\\\x\\\\package.json.lock'\n}\nNode.js v24.19.0\n";
        assert!(is_transient_access_error(full));
        assert!(is_transient_access_error("npm error code EBUSY\nresource busy"));
        assert!(!is_transient_access_error("npm error code E404\nNot found"));
        assert!(!is_transient_access_error(""));
        // 摘要以报错行打头，EPERM 字样一眼可见
        let s = install::failure_summary(full);
        assert!(s.starts_with("Error: EPERM: operation not permitted"), "{s}");
        assert!(s.contains("code: 'EPERM'"), "{s}");
    }

    /// 摘要：有报错行取报错行前 3 条；没有则取末尾 3 行并保持原顺序；超长截断。
    #[test]
    fn summary_prefers_error_lines_then_falls_back_to_the_tail() {
        assert_eq!(install::failure_summary("a\n\nb\n   \nc\n"), "a | b | c");
        assert_eq!(install::failure_summary("1\n2\n3\n4\n5\n"), "3 | 4 | 5");
        assert_eq!(install::failure_summary(""), "无输出");
        let npm = "npm warn deprecated\nnpm error code EPERM\nnpm error syscall open\nnpm error path C:\\x\nnpm error errno EPERM\n";
        assert_eq!(install::failure_summary(npm), "npm error code EPERM | npm error syscall open | npm error path C:\\x");
        assert!(install::failure_summary(&"x".repeat(1000)).chars().count() <= 401);
    }

    /// 子进程以「访问被拒」失败时，Outcome 要如实标出 access_refused（判定看全文）；
    /// stdout 原样带回（查 SDK 版本用）。
    #[cfg(windows)]
    #[test]
    fn run_logged_flags_an_access_refused_failure() {
        let Some(_) = runtime::tests::isolated_case("cua_provider::tests::run_logged_flags_an_access_refused_failure", |_| {}) else {
            return;
        };
        let mut c = Command::new("cmd");
        c.args(["/C", "echo Error: EPERM: operation not permitted, open 'x.lock' 1>&2 & echo } 1>&2 & exit /b 1"]);
        let o = run_logged(&mut c, Duration::from_secs(20)).unwrap();
        assert!(!o.success);
        assert!(o.access_refused, "{:?}", o.stderr_tail);
        assert!(o.stderr_tail.starts_with("Error: EPERM"), "{:?}", o.stderr_tail);
        // 普通失败不算访问被拒
        let mut c = Command::new("cmd");
        c.args(["/C", "echo no such package 1>&2 & exit /b 1"]);
        let o = run_logged(&mut c, Duration::from_secs(20)).unwrap();
        assert!(!o.success && !o.access_refused, "{:?}", o.stderr_tail);
        // stdout 与 stderr 各归各位
        let mut c = Command::new("cmd");
        c.args(["/C", "echo 10.0.404 [sdk] & echo warning X 1>&2 & exit /b 0"]);
        let o = run_logged(&mut c, Duration::from_secs(20)).unwrap();
        assert!(o.success);
        assert_eq!(o.stdout.trim(), "10.0.404 [sdk]");
        assert!(o.stderr_tail.contains("warning X"), "{:?}", o.stderr_tail);
    }

    /* ── 隔离的运行时根（isolated_case 在子进程里重跑同名测试，运行时根与日志都在临时目录） ── */

    /// 运行时的 npm 包自带官方 helper（0.2.3-alpha.4 起）时的托管块：只有条目本身（带组合包的
    /// config），不写 helperPath；仍被认作官方 Windows 后端模式；组合包没给 config 时连
    /// `config:` 都不写（写了等于把它改成 null）；用户关掉条目后模式不变。
    #[test]
    fn bundled_helper_block_has_no_helper_path() {
        let block = helper_block("\n", &bundled_spec());
        assert_eq!(block, format!("- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  config:\n    agentPreset: ptc\n"));
        assert_eq!(block_helper_path(&block), None);
        assert_eq!(managed_kind(&block), ManagedKind::Helper);
        let text = upsert_helper_block(USER_PATCH, &bundled_spec());
        assert_eq!(overlay_mode(&text), OverlayMode::Helper);
        assert_eq!(block_helper_path(block_body(&text).unwrap()), None);
        assert_eq!(remove_block(&text), USER_PATCH, "移除块后用户内容逐字节还原");
        // 与本机构建的写法只差 helperPath 一行
        assert_eq!(
            helper_block("\n", &bundle_spec(Path::new(r"C:\h\e.exe"))),
            format!("{block}    helperPath: 'C:\\h\\e.exe'\n")
        );
        let bare = HelperSpec { helper: None, id: "cua-windows".into(), config: Vec::new() };
        assert_eq!(helper_block("\n", &bare), format!("- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n"));
        assert_eq!(managed_kind(&helper_block("\n", &bare)), ManagedKind::Helper);
        let off = text.replace("    agentPreset: ptc\n", "    agentPreset: ptc\n  disabled: true\n");
        assert_eq!(overlay_mode(&off), OverlayMode::Helper);
    }

    /// 自带运行时「在场」的最小假件（ready_root 只看三个文件）、已安装 dsh 的版本、组合包 patch；
    /// profile `web`（被测）、`fresh`（同样选了组合包、未托管）、`plain`（没选组合包）。
    #[cfg(windows)]
    fn isolated_cua_setup(name: &str) -> Option<PathBuf> {
        runtime::tests::isolated_case(name, |dir| {
            let mk = |p: &Path, text: &str| {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            };
            let data = runtime::tests::data_base(dir).join("dsh-desktop-app-data");
            mk(&data.join("node/node.exe"), "");
            mk(&data.join("node/node_modules/npm/bin/npm-cli.js"), "");
            mk(&data.join("node/node_modules/@deepseek-ai/dsh/lib/bin.js"), "");
            mk(
                &data.join("node/node_modules/@deepseek-ai/dsh/package.json"),
                r#"{"name":"@deepseek-ai/dsh","version":"0.2.3-alpha.3"}"#,
            );
            mk(
                &data.join("node/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai/dsh-cua-bundle/cordis.patch.yml"),
                BUNDLE_PATCH,
            );
            let profiles = data.join("home/profiles");
            let with_cua = r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-cua-bundle"]}}}"#;
            mk(&profiles.join("web/package.json"), with_cua);
            mk(&profiles.join("web/cordis.patch.yml"), USER_PATCH);
            mk(&profiles.join("fresh/package.json"), with_cua);
            mk(&profiles.join("fresh/cordis.patch.yml"), USER_PATCH);
            mk(&profiles.join("plain/package.json"), r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base"]}}}"#);
            mk(&profiles.join("plain/cordis.patch.yml"), USER_PATCH);
        })
    }

    #[cfg(windows)]
    fn profile_patch(name: &str) -> String {
        std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml")).unwrap()
    }

    #[cfg(windows)]
    fn write_profile(name: &str, text: &str) {
        std::fs::write(profiles_root().join(name).join("cordis.patch.yml"), text).unwrap();
    }

    #[cfg(windows)]
    fn write_bundle(text: &str) {
        std::fs::write(
            runtime::dsh_package_dir().unwrap().join("node_modules").join(CUA_BUNDLE).join("cordis.patch.yml"),
            text,
        )
        .unwrap();
    }

    #[cfg(windows)]
    fn make_helper(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "fake").unwrap();
    }

    /// `standalone_helper_rows` 的形状：注册器排最前（rc.2 的 cua-windows inject
    /// `computerUse`，没有它加载不起来）；cua-windows 条目原样搬（inject、用户开关、config），
    /// 没有时补 inject；ui-cua（提供三个 preference 服务）与 app-cast / cua-animations 一并
    /// 携带；`dsh-cua-macos` 是 darwin 门控且 rc.2 树已不带，不接管。
    #[cfg(windows)]
    #[test]
    fn standalone_rows_carry_the_retired_bundle_entries() {
        let existing = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n  config:\n    agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(existing), "\n");
        assert!(
            rows.starts_with("- id: cua-provider-registry\n  name: '@deepseek-ai/dsh-computer-use'\n"),
            "注册器排最前：{rows}"
        );
        assert!(
            rows.contains(existing),
            "cua-windows 条目原样搬（inject、用户开关、config）：{rows}"
        );
        for (id, name) in [
            ("ui-cua", "@deepseek-ai/dsh-cua"),
            ("frame-forwarding", "@deepseek-ai/dsh-frame-forwarding"),
            ("app-cast", "@deepseek-ai/dsh-app-cast"),
            ("cua-animations", "@deepseek-ai/dsh-cua-animations"),
        ] {
            assert!(rows.contains(&format!("- id: {id}\n  name: '{name}'")), "{id}: {rows}");
        }
        assert!(rows.contains("inject: [cuaPreviewPreference]"), "{rows}");
        assert!(rows.contains("inject: [cuaAnimationPreference]"), "{rows}");
        assert!(!rows.contains("cua-macos"), "darwin 门控且树里已不带：{rows}");

        // 旧写法的块（无 inject——bundle 在时它由组合包提供）：接管时补上
        let legacy = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: true\n  config:\n    agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(legacy), "\n");
        assert!(
            rows.contains(
                "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n"
            ),
            "缺 inject 时补在 name 之后：{rows}"
        );

        // 没有现有块：按组合包当年的写法兜底（inject 必须自带）
        let fallback = standalone_helper_rows(None, "\n");
        assert!(
            fallback.contains("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n"),
            "{fallback}"
        );

        // 嵌套条目（组合包 patch 的 `- insert:` 形态）也能归一提取
        let nested = "- insert:\n    - id: cua-windows\n      name: '@deepseek-ai/dsh-cua-windows'\n      inject: [cuaInputPreference]\n      config:\n        agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(nested), "\n");
        assert!(
            rows.contains("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  config:\n    agentPreset: ptc\n"),
            "嵌套归一成顶层写法：{rows}"
        );
    }

    /// 启动自检在隔离的运行时根里走真实路径。Cua Driver 块：首版块原位补上「停用共享权限
    /// 界面」，用户内容与其余 profile 逐字节不动；重复执行幂等；拿不准条目 id 时不动现有块；
    /// 上游改名后跟着改；**用户在插件页改过的开关原样保留并告知**（2026-12-02 教训）。
    #[cfg(windows)]
    #[test]
    fn startup_refresh_updates_the_first_release_block() {
        const NAME: &str = "cua_provider::tests::startup_refresh_updates_the_first_release_block";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        assert_eq!(profile_mode("web"), OverlayMode::Default, "前提：隔离环境里 web 起始为组合包默认");
        assert!(!any_profile_managed());
        assert!(refresh_managed_blocks().is_empty(), "未托管的 profile 不产生提示、不写盘");
        assert_eq!(profile_patch("web"), USER_PATCH);

        // ① 首版块：补上停用共享权限界面那一条，用户内容不动
        write_profile("web", &first_release_patch(USER_PATCH));
        let notes = refresh_managed_blocks();
        let expected = upsert_block(USER_PATCH, SHARED_UI_ENTRY);
        assert_eq!(profile_patch("web"), expected, "旧块原位更新：只多出停用共享权限界面那一条");
        assert_eq!(profile_patch("fresh"), USER_PATCH, "未切换的 profile 不得被写入");
        assert_eq!(profile_patch("plain"), USER_PATCH);
        assert_eq!(notes, vec!["web：覆盖层托管块已对齐到当前写法（停用共享权限界面）".to_string()]);
        assert!(any_profile_managed());
        assert!(refresh_managed_blocks().is_empty(), "已是现状：重复执行不产生第二个块，也不再有提示");
        assert_eq!(profile_patch("web"), expected);

        // ② 用户在插件页手动打开两个条目（真机：disabled 被原位改成 false）——不得改回，要告知
        let user_file = toggled(&expected);
        write_profile("web", &user_file);
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), user_file, "用户改过的开关不得被改回");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("web：") && notes[0].contains("已按你的改动保留") && notes[0].contains("启用官方 Windows 后端"),
            "{}",
            notes[0]
        );
        // 插件页重写后在块末多出空行：排版归标准块，开关仍归用户；提示里如实写「开关保留」
        write_profile(
            "web",
            &user_file.replace(&format!("      name: '{NATIVE_PLUGIN}'\n{END}"), &format!("      name: '{NATIVE_PLUGIN}'\n\n{END}")),
        );
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), user_file);
        assert!(
            notes.iter().any(|n| n.contains("已对齐到当前写法（你改过的开关保留）")),
            "{notes:?}"
        );
        assert!(notes.iter().all(|n| !n.contains("停用共享权限界面")), "用户开着面板时不能说成已停用：{notes:?}");

        // ③ 组合包 patch 里找不到共享权限界面（读不到或上游改了写法）：拿不准 id，不动现有块
        write_profile("web", &first_release_patch(USER_PATCH));
        write_bundle(&BUNDLE_PATCH.replace("@deepseek-ai/dsh-cua'", "@deepseek-ai/dsh-other'"));
        refresh_managed_blocks();
        assert_eq!(profile_patch("web"), first_release_patch(USER_PATCH), "拿不准条目 id 时不得改动现有块");

        // ④ 上游给条目改了名：已切换的块跟着改
        write_bundle(&BUNDLE_PATCH.replace("ui-cua", "permission-ui"));
        refresh_managed_blocks();
        assert_eq!(profile_patch("web"), upsert_block(USER_PATCH, "permission-ui"));
        assert!(!block_disables_shared_ui(&first_release_patch(USER_PATCH)));
        assert!(block_disables_shared_ui(&profile_patch("web")));
        assert_eq!(profile_patch("fresh"), USER_PATCH);
    }

    /// helper 模式的启动自检：块指向的 helper 不在 → 只提醒不改；当前运行时版本的 helper 在位而块
    /// 指着别处（升级后重建完）→ 原位重指向，用户在条目上加的 `disabled` 保留；已是现状不写盘。
    /// 条目配置按已安装组合包对齐（官方 include 整键覆盖 config：组合包给的 `agentPreset` 与新加
    /// 的键都得跟上）；拿不准（行内流式 config）就不写并说明；组合包里找不到该条目时退用块里
    /// 现有的配置。不再被引用的旧版本 helper 由 prune_helpers 清理，仍被引用的与当前版本的保留。
    #[cfg(windows)]
    #[test]
    fn startup_refresh_repoints_the_helper_block() {
        const NAME: &str = "cua_provider::tests::startup_refresh_repoints_the_helper_block";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        let current = helper_exe(VERSION);
        let gone = Path::new(r"C:\gone\cache\cua-helper\0.2.2-rc.5\win-x64\dsh-cua-windows.exe");
        // ① helper 不在位：只提醒
        write_profile("web", &helper_patch(gone));
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), helper_patch(gone), "helper 不在位时不得改文件");
        assert!(
            notes.iter().any(|n| n.starts_with("web：") && n.contains("不在位") && n.contains("重建官方 Windows 后端的 helper")),
            "{notes:?}"
        );
        assert_eq!(profile_mode("web"), OverlayMode::Helper);
        assert_eq!(current_mode(), Some(OverlayMode::Helper));
        assert!(helper_out_of_date(), "helper 缺失时托盘应给出「重建」");
        assert!(any_profile_managed(), "已托管（哪怕 helper 缺失）不再提示「后端缺失」");

        // ② 当前版本的 helper 就位（升级后重建完）：重指向
        make_helper(&current);
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), helper_patch(&current));
        assert!(notes.iter().any(|n| n.starts_with("web：") && n.contains("已指向当前运行时版本")), "{notes:?}");
        assert_eq!(profile_patch("fresh"), USER_PATCH, "未托管的 profile 不得被写入");
        assert!(!helper_out_of_date());
        assert!(refresh_managed_blocks().is_empty(), "已指向且在位：不再有提示");
        assert_eq!(profile_patch("web"), helper_patch(&current));

        // ③ 用户在插件页关掉了 cua-windows（条目上加了 disabled: true）：重指向时保留这个取舍
        let off = helper_patch(gone).replace("  config:\n", "  disabled: true\n  config:\n");
        write_profile("web", &off);
        refresh_managed_blocks();
        let text = profile_patch("web");
        assert!(text.contains(&format!("    helperPath: '{}'\n  disabled: true\n", current.display())), "{text}");
        assert_eq!(overlay_mode(&text), OverlayMode::Helper);
        // 用户自己关掉的条目，壳不替他打开
        assert!(!helper_out_of_date());

        // ④ 清理旧版本 helper：被 profile 引用的与当前版本的保留，其余删掉
        let helpers = runtime::runtime_root().join("cache/cua-helper");
        let old = helpers.join("0.2.2-rc.5/win-x64/dsh-cua-windows.exe");
        make_helper(&old);
        let stale = helpers.join("0.2.1/win-x64/dsh-cua-windows.exe");
        make_helper(&stale);
        let mk_profile = |name: &str| {
            let dir = profiles_root().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("package.json"),
                r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-cua-bundle"]}}}"#,
            )
            .unwrap();
        };
        mk_profile("old");
        write_profile("old", &helper_patch(&old));
        prune_helpers(VERSION);
        assert!(!stale.parent().unwrap().exists(), "没人引用的旧版本要清掉");
        assert!(old.is_file() && current.is_file(), "被引用的与当前版本的保留");
        // 引用换一种写法（正斜杠、大小写不同——手改过的路径）同样算被引用
        let spelled = old.display().to_string().replace('\\', "/").to_uppercase();
        write_profile("old", &helper_patch(Path::new(&spelled)));
        prune_helpers(VERSION);
        assert!(old.is_file(), "路径写法不同也算被引用：{spelled}");
        write_profile("old", &helper_patch(&current));
        prune_helpers(VERSION);
        assert!(!old.is_file(), "不再被引用后清掉");
        assert!(current.is_file());

        // ⑤ 块还是旧写法（没带组合包给的 agentPreset——比如升级时没来得及重建）：按已安装组合包
        //    对齐条目配置；少了它，合成时 cua-windows 就不挂在对应的预设下
        write_profile("web", &upsert_helper_block(USER_PATCH, &plain_spec(&current)));
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), helper_patch(&current), "条目配置按已安装组合包补齐");
        assert!(notes.iter().any(|n| n.starts_with("web：") && n.contains("已按已安装组合包对齐")), "{notes:?}");
        assert!(refresh_managed_blocks().is_empty(), "已对齐：不再有提示");

        // ⑥ 组合包给 cua-windows 多了一个键：跟上；用户关掉的 cua-windows 仍关着
        write_profile("web", &helper_patch(&current).replace("  config:\n", "  disabled: true\n  config:\n"));
        write_bundle(&BUNDLE_PATCH.replace("        agentPreset: ptc\n    - id: ui-cua", "        agentPreset: ptc\n        maxSteps: 12\n    - id: ui-cua"));
        refresh_managed_blocks();
        let text = profile_patch("web");
        assert!(text.contains("    agentPreset: ptc\n    maxSteps: 12\n    helperPath: "), "{text}");
        assert!(text.contains(&format!("    helperPath: '{}'\n  disabled: true\n", current.display())), "用户关掉的开关保留：{text}");
        write_bundle(BUNDLE_PATCH);

        // ⑦ 拿不准就不写并说明：组合包把 config 写成了行内流式
        let before = profile_patch("web");
        write_bundle(&BUNDLE_PATCH.replace("      config:\n        agentPreset: ptc\n    - id: ui-cua", "      config: { agentPreset: ptc }\n    - id: ui-cua"));
        let notes = refresh_managed_blocks();
        assert_eq!(profile_patch("web"), before, "拿不准条目配置时不得改文件");
        assert!(notes.iter().any(|n| n.starts_with("web：") && n.contains("未对齐") && n.contains("行内写法")), "{notes:?}");
        write_bundle(BUNDLE_PATCH);
        refresh_managed_blocks();
        assert!(refresh_managed_blocks().is_empty(), "对齐之后不再有提示");

        // ⑧ 组合包里找不到 cua-windows 条目（上游改了包名）：读不到新的，退用块里现有的 id 与配置
        write_profile("web", &helper_patch(gone));
        write_bundle(&BUNDLE_PATCH.replace("dsh-cua-windows", "dsh-cua-windows-v2"));
        refresh_managed_blocks();
        assert_eq!(profile_patch("web"), helper_patch(&current), "退用现有块里的配置重指向，agentPreset 不丢");
        write_bundle(BUNDLE_PATCH);
        // ①～⑧ 之后未托管的 profile 始终没被写过
        assert_eq!(profile_patch("fresh"), USER_PATCH);
    }

    /// 组合包被上游移除（dsh 0.3.0-rc.2 起）后的启动自检：托管块按新写法接管原组合包条目
    /// （注册器最要紧——rc.2 的 cua-windows inject `computerUse`，没有它加载不起来；inject、
    /// 用户开关与条目配置保留），选过组合包的 profile（托管与否）清单里的失效引用统一摘除；
    /// 幂等；没选组合包的 profile 不动。
    #[cfg(windows)]
    #[test]
    fn migrate_bundle() {
        const NAME: &str = "cua_provider::tests::migrate_bundle";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        // rc.2 世界：组合包不在位、注册器包在位；包自带的 helper 照旧在位
        let modules = runtime::dsh_package_dir().unwrap().join("node_modules");
        let bundle_dir = modules.join(CUA_BUNDLE).canonicalize().unwrap();
        std::fs::remove_dir_all(&bundle_dir).unwrap();
        std::fs::create_dir_all(modules.join(COMPUTER_USE_PLUGIN)).unwrap();
        make_bundled_helper();
        assert!(bundle_retired(), "前提：判定为组合包已移除");
        // 用户的托管块：v0.1.99 时代的写法（cua-windows 无 inject——bundle 在时它由组合包提供），
        // 用户在插件页把 cua-windows 关掉了
        let old_body = format!(
            "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n  config:\n    agentPreset: ptc\n"
        );
        write_profile("web", &upsert_with(USER_PATCH, &old_body));
        assert_eq!(profile_mode("web"), OverlayMode::Helper);

        let notes = refresh_managed_blocks();
        let text = profile_patch("web");
        let body = block_body(&text).unwrap();
        assert!(
            body.starts_with("- id: cua-provider-registry\n  name: '@deepseek-ai/dsh-computer-use'\n"),
            "注册器排最前（cua-windows inject `computerUse`）：{body}"
        );
        assert!(
            body.contains(
                "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n  config:\n    agentPreset: ptc\n"
            ),
            "cua-windows 原样接管且补上 inject（bundle 不在了没人提供），用户开关与配置保留：{body}"
        );
        assert!(body.contains("- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'"), "ui-cua 一并携带（三个 preference 服务由它提供）：{body}");
        assert!(body.contains("- id: frame-forwarding"), "{body}");
        assert!(body.contains("- id: app-cast"), "{body}");
        assert!(body.contains("- id: cua-animations"), "{body}");
        assert_eq!(overlay_mode(&text), OverlayMode::Helper);
        assert_eq!(remove_block(&text), USER_PATCH, "用户内容逐字节不动");
        // 选过组合包的 profile（托管与否）清单里的失效引用都摘了
        for name in ["web", "fresh"] {
            let manifest = std::fs::read_to_string(profiles_root().join(name).join("package.json")).unwrap();
            assert!(!manifest.contains("dsh-cua-bundle"), "{name}: {manifest}");
        }
        assert!(notes.iter().any(|n| n.contains("组合包已被上游移除")), "{notes:?}");
        // 摘除后 web 退出托管清单（块已自足，不需要壳再对齐）；再跑一轮无提示
        assert!(refresh_managed_blocks().is_empty(), "已迁移：不再有提示");
        assert_eq!(profile_patch("web"), text, "已迁移：不写盘");
        // 没选组合包的 profile 不动
        assert_eq!(profile_patch("plain"), USER_PATCH);
    }

    #[cfg(windows)]
    fn make_bundled_helper() -> PathBuf {
        let exe = runtime::dsh_package_dir()
            .unwrap()
            .join("node_modules")
            .join(WINDOWS_PLUGIN)
            .join("native/bin/win-x64")
            .join(HELPER_EXE);
        make_helper(&exe);
        exe
    }

    /// 包自带 helper 的查找按 npm 的两种布局各找一次：应用自带运行时是嵌套在 dsh 包自己的
    /// node_modules 下；平铺在 @deepseek-ai 下的那种以前把路径拼错了（多了一层 @deepseek-ai，
    /// 永远找不到）。两处都有时嵌套的那份优先——与 Node 的解析顺序一致。
    #[cfg(windows)]
    #[test]
    fn bundled_helper_is_found_in_both_npm_layouts() {
        const NAME: &str = "cua_provider::tests::bundled_helper_is_found_in_both_npm_layouts";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        assert_eq!(bundled_helper_exe(), None, "前提：隔离环境里的包不带 helper");
        let package = runtime::dsh_package_dir().unwrap();
        let flat = package
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(WINDOWS_PLUGIN)
            .join("native/bin/win-x64")
            .join(HELPER_EXE);
        make_helper(&flat);
        assert_eq!(bundled_helper_exe(), Some(flat.clone()), "平铺在 @deepseek-ai 下的包");
        let nested = make_bundled_helper();
        assert_eq!(bundled_helper_exe(), Some(nested.clone()), "两处都有时嵌套的那份优先");
    }

    /// 运行时的 npm 包自带官方 helper（0.2.3-alpha.4 起）时的启动自检：已有的 `helperPath` 块改写
    /// 为不带 `helperPath`（旧 helper 与新插件不是同一个版本），条目配置与用户改过的开关保留、
    /// 用户内容逐字节不动；本机构建的旧 helper 不再被引用，随之清理；此后没有要壳托管的
    /// helper，托盘也不再给「重建」；已是现状不写盘。启用（switch_profile）写出的就是这种块。
    /// 包不带 helper 时一切照旧（见上一个用例）。
    #[cfg(windows)]
    #[test]
    fn startup_refresh_switches_to_the_bundled_helper() {
        const NAME: &str = "cua_provider::tests::startup_refresh_switches_to_the_bundled_helper";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        assert_eq!(bundled_helper_exe(), None, "前提：隔离环境里的包不带 helper");
        let local = runtime::runtime_root().join("cache/cua-helper/0.2.2-rc.5/win-x64/dsh-cua-windows.exe");
        make_helper(&local);
        // 用户在插件页把 cua-windows 关掉了（只动托管块里那个条目上的 disabled）
        let off = helper_patch(&local).replace(
            &format!("  name: '{WINDOWS_PLUGIN}'\n  config:\n"),
            &format!("  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n  config:\n"),
        );
        write_profile("web", &off);
        assert_eq!(remove_block(&off), USER_PATCH, "前提：手写的开关只落在托管块的条目上");
        // 先把手写的开关归到标准位置（排版归标准块，开关仍归用户），下面的断言才只看语义
        refresh_managed_blocks();
        let off = profile_patch("web");
        assert!(refresh_managed_blocks().is_empty(), "包不带 helper：块指着在位的本机构建 helper，不动");
        assert_eq!(profile_patch("web"), off);

        let bundled = make_bundled_helper();
        assert_eq!(bundled_helper_exe(), Some(bundled.clone()));
        assert!(helper_out_of_date(), "块还留着 helperPath：托盘应给出修复入口");
        let notes = refresh_managed_blocks();
        let text = profile_patch("web");
        let body = block_body(&text).unwrap();
        assert_eq!(block_helper_path(body), None, "改用官方包自带的 helper 后不再写 helperPath：{text}");
        assert!(body.contains("    agentPreset: ptc"), "组合包给的条目配置保留：{text}");
        assert!(body.contains("  disabled: true"), "用户关掉的开关保留：{text}");
        assert_eq!(overlay_mode(&text), OverlayMode::Helper);
        assert_eq!(remove_block(&text), USER_PATCH, "用户内容逐字节不动");
        assert_eq!(profile_patch("fresh"), USER_PATCH, "未托管的 profile 不得被写入");
        assert!(
            notes.iter().any(|n| n == "web：官方 Windows 后端的托管块已改用官方包自带的 helper（不再写 helperPath）"),
            "{notes:?}"
        );
        assert!(!local.is_file(), "本机构建的旧 helper 不再被引用，应被清理");
        assert!(!helper_out_of_date());
        assert!(helper_exes_in_use().is_empty(), "官方包自带 helper 时没有要壳托管的 helper");
        assert!(refresh_managed_blocks().is_empty(), "已是现状：不再有提示");
        assert_eq!(profile_patch("web"), text, "已是现状：不写盘");

        // 没切换过的 profile 启用官方 Windows 后端：写出的就是不带 helperPath 的块
        write_profile("web", USER_PATCH);
        let msg = switch_profile("web", &Plan { provider: Provider::CuaWindows, helper: Some(bundled_spec()) }).unwrap();
        assert!(msg.contains("已写入官方 Windows 后端的托管块"), "{msg}");
        assert_eq!(profile_patch("web"), upsert_helper_block(USER_PATCH, &bundled_spec()));
        assert_eq!(profile_mode("web"), OverlayMode::Helper);
    }

    /// 假运行器：记录每条命令；`dotnet --list-sdks` 报给定的 SDK 列表、`git --version` 正常；
    /// `git clone` 造出源码目录、`sparse-checkout set` 造出工程文件、`dotnet publish` 在
    /// --output 目录里造出主程序与一个伴生文件。
    #[cfg(windows)]
    fn fake_runner(sdks: &'static str) -> (Arc<Mutex<Vec<Vec<String>>>>, impl Fn(&mut Command, Duration) -> Result<Outcome, String>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&calls);
        let run = move |c: &mut Command, _cap: Duration| -> Result<Outcome, String> {
            let program = c.get_program().to_string_lossy().to_string();
            let dotnet = program.rsplit(['\\', '/']).next().is_some_and(|p| p == "dotnet" || p == "dotnet.exe");
            let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().to_string()).collect();
            recorder.lock().unwrap().push(args.clone());
            let mut stdout = String::new();
            let outcome = (|| -> Result<(), String> {
                let git = program == "git";
                match (dotnet, args.first().map(String::as_str)) {
                    (true, Some("--list-sdks")) => stdout.push_str(sdks),
                    // git -c core.longpaths=true clone --depth 1 … <src>
                    _ if git && args.iter().any(|a| a == "clone") => {
                        std::fs::create_dir_all(Path::new(args.last().unwrap()).join(".git")).unwrap();
                    }
                    // git -C <src> sparse-checkout set <dir>
                    _ if git && args.iter().any(|a| a == "sparse-checkout") => {
                        assert_eq!(args[0], "-C");
                        assert_eq!(args[2..4], ["sparse-checkout", "set"]);
                        let project = Path::new(&args[1]).join(&args[4]).join("entry").join("CuaWindows.csproj");
                        std::fs::create_dir_all(project.parent().unwrap()).unwrap();
                        std::fs::write(&project, "<Project/>").unwrap();
                    }
                    _ if git && args.first().map(String::as_str) == Some("--version") => {
                        stdout.push_str("git version 2.56.0.windows.4\n");
                    }
                    (true, Some("publish")) => {
                        assert!(
                            c.get_current_dir().unwrap().to_string_lossy().replace('\\', "/").ends_with(UPSTREAM_PACKAGE),
                            "须在包目录执行：{:?}",
                            c.get_current_dir()
                        );
                        let out = Path::new(&args[args.iter().position(|a| a == "--output").unwrap() + 1]);
                        std::fs::create_dir_all(out).unwrap();
                        std::fs::write(out.join(HELPER_EXE), "MZ-fake").unwrap();
                        std::fs::write(out.join("dsh-cua-windows.dll"), "fake").unwrap();
                    }
                    _ => return Err(format!("测试没有预期这条命令：{program} {args:?}")),
                }
                Ok(())
            })();
            Ok(Outcome {
                success: outcome.is_ok(),
                stdout,
                stderr_tail: outcome.clone().err().unwrap_or_default(),
                access_refused: false,
            })
        };
        (calls, run)
    }

    /// 构建按官方步骤走：查 .NET SDK → 查 git → 克隆（官方仓库、同版本 tag、稀疏、不带 blob）→
    /// 稀疏检出只取 helper 所在包的 native 目录 → 在包目录执行与官方包
    /// `scripts.build:native:x64` 逐项一致的 `dotnet publish`（只换输出目录）→ 产物整目录就位 →
    /// 构建目录清掉。已在位时什么都不跑。没有 .NET 10 SDK 时说清缺什么、不落任何文件。
    #[cfg(windows)]
    #[test]
    fn build_helper_follows_the_official_steps_then_places_and_cleans() {
        const NAME: &str = "cua_provider::tests::build_helper_follows_the_official_steps_then_places_and_cleans";
        let Some(_) = runtime::tests::isolated_case(NAME, |_| {}) else {
            return;
        };
        let (recorded, run) = fake_runner("8.0.100 [C:\\Program Files\\dotnet\\sdk]\n10.0.404 [C:\\Program Files\\dotnet\\sdk]\n");
        let exe = ensure_helper_with(VERSION, &run).unwrap();
        assert_eq!(exe, helper_exe(VERSION));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-fake");
        assert!(exe.parent().unwrap().join("dsh-cua-windows.dll").is_file(), "产物整目录就位，不只主程序");
        let build_root = runtime::runtime_root().join("cache").join("cua-helper-build");
        let left: Vec<String> = std::fs::read_dir(&build_root)
            .map(|it| it.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "构建目录（含中间产物）必须清掉：{left:?}");
        let calls = recorded.lock().unwrap().clone();
        assert_eq!(calls.len(), 5, "{calls:?}");
        assert_eq!(calls[0], ["--list-sdks"]);
        assert_eq!(calls[1], ["--version"]);
        let clone = &calls[2];
        assert_eq!(clone[..3], ["-c", "core.longpaths=true", "clone"], "长路径：克隆后的 .NET 构建产物会超过 MAX_PATH");
        for flag in ["--depth", "--branch", "--single-branch", "--filter=blob:none", "--sparse"] {
            assert!(clone.iter().any(|a| a == flag), "{flag} 不在克隆参数里：{clone:?}");
        }
        let branch = clone.iter().position(|a| a == "--branch").unwrap();
        assert_eq!(clone[branch + 1], format!("dsh-v{VERSION}"), "源码版本必须与运行时同版本");
        assert!(clone.iter().any(|a| a == UPSTREAM_REPO));
        assert_eq!(calls[3][2..], ["sparse-checkout", "set", "packages/experimental/cua-windows/native"]);
        let publish = &calls[4];
        let out = publish.iter().position(|a| a == "--output").unwrap();
        assert_eq!(
            publish[..=out],
            ["publish", "native/entry/CuaWindows.csproj", "--configuration", "Release", "--runtime", "win-x64", "--self-contained", "true", "--output"],
            "与官方包 scripts.build:native:x64 逐项一致"
        );
        assert_eq!(publish[out + 2..], ["-p:EnableWindowsTargeting=true"]);
        assert!(publish[out + 1].replace('\\', "/").contains("/cua-helper-build/"), "输出先落在构建目录，成功后才就位");

        // 已在位：不再运行任何命令
        assert_eq!(ensure_helper_with(VERSION, &run).unwrap(), exe);
        assert_eq!(recorded.lock().unwrap().len(), 5);

        // 没有 .NET 10 SDK：说清缺什么，不落任何文件、不往下走
        std::fs::remove_dir_all(exe.parent().unwrap()).unwrap();
        let (calls, run) = fake_runner("8.0.100 [C:\\Program Files\\dotnet\\sdk]\n9.0.100 [C:\\Program Files\\dotnet\\sdk]\n");
        let err = ensure_helper_with(VERSION, &run).unwrap_err();
        assert!(err.contains(".NET 10") && err.contains("已试"), "{err}");
        assert!(!exe.parent().unwrap().exists());
        assert!(std::fs::read_dir(&build_root).map(|mut it| it.next().is_none()).unwrap_or(true), "缺 SDK 时不该留下构建目录");
        let seen = calls.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "PATH 上的 dotnet 与固定位置各试一次：{seen:?}");
        // git 不可用：同样到此为止
        let (calls, run) = fake_runner("10.0.404 [C:\\Program Files\\dotnet\\sdk]\n");
        let no_git = move |c: &mut Command, cap: Duration| {
            if c.get_program() == "git" {
                Ok(Outcome { success: false, stdout: String::new(), stderr_tail: String::new(), access_refused: false })
            } else {
                run(c, cap)
            }
        };
        let err = ensure_helper_with(VERSION, &no_git).unwrap_err();
        assert!(err.contains("git"), "{err}");
        let seen = calls.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "git 不可用时查完 SDK 就该停，不往下克隆：{seen:?}");
        assert!(std::fs::read_dir(&build_root).map(|mut it| it.next().is_none()).unwrap_or(true), "git 不可用时不该留下构建目录");
    }
}
