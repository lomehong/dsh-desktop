//! 运行时安装与升级：便携 Node + 固定版本 dsh 装入应用数据目录
//! （Windows %LOCALAPPDATA%\dsh-desktop-app-data，macOS ~/Library/Application Support/dsh-desktop-app-data）。
//! 全程使用系统自带工具（curl 下载、tar 解压：Windows/macOS 为 bsdtar，Linux 为 gnu tar），
//! 零新增 Rust 依赖；下载走 npmmirror 镜像，nodejs.org / npm 官方源兜底。
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::runtime::{self, no_window};
use crate::{status, supervisor};
use tauri::Manager;

/// 固定的 dsh 基线版本（全新环境首装用；升级走 alpha/latest/next 三 tag 预发布
/// 感知择新，可用 DSH_DESKTOP_DSH_VERSION 固定）。基线必须跟上插件生态的 API 代际：
/// profile 插件（如 dsh-better-sidebar@0.18）的 peer 依赖按当前线构建，基线落后
/// 会让插件因 API 缺符号（settingsNamespace）加载失败（真实故障 2026-09）。
/// 基线还必须**紧跟上游最新发布**：dsh 主包的 @deepseek-ai/* 子依赖是 caret 范围
/// 且 npm -g 无锁文件——上游发布新版后，旧基线的全新安装会解析到新子包形成
/// 主/子版本混装树（实测 0.1.6-alpha.1 基线在 alpha.2 发布后：dsh-app-boot 被
/// 解析成 alpha.2，缺 watchUserPatches 导出 → SyntaxError 启动即崩）。基线跟进
/// 最新版 = 主子版本一致。根治需上游 exact 钉版或全局锁文件。
///
///// 当前基线 0.4.1-alpha.2（2027-01-01 npm 逐包实测核查，对照真机已装的 0.4.0-rc.1；跨小版本线
/// 0.4.0→0.4.1。上游 dist-tags：`alpha` 指 0.4.1-alpha.2，`latest`/`next` 指 0.4.0-rc.2，另有 `stage`
/// 指 0.0.0-stage.1；壳按预发布感知择新取 alpha.2，中间的 0.4.0-rc.2 未单独适配）：
/// 发布完整性 88/88 精确钉版子依赖在两个 registry 的 packument 里都有，隔离安装全部解析到 alpha.2
/// （96 总依赖/93 个 @deepseek-ai/88 钉版；npmmirror 与 npmjs 各装出 820 包，包集合一致；rc.1 是
/// 816 包）。依赖表相对 rc.1：零移除，新增 dsh-tool-cua；依赖层另多出 dsh-deepseek-account-notifications、
/// dsh-shell-local、dsh-file-lock。vendor 五包换到预发布范围（cordis ~4.3.1-alpha.3、schemastery
/// ~3.21.1-alpha.3、cordis-plugin-timer ~1.4.1-alpha.3、cordis-plugin-loader ~1.3.1-alpha.3、
/// cordis-plugin-include ~1.3.1-alpha.3；cosmokit 1.11.1-alpha.3）——include 的代码未变（补丁算法
/// 不变），cordis 与 loader 的改动是 fiber 生命周期 API（`fiber.isLive`/`isReady`/`isDisposed` 取代
/// 可空的 `fiber.uid` 与 `assertActive()`、`CordisError` 改名 `FiberError`、fiber 变 thenable、
/// `fiber.inject` 改只读并新增 `fiber.setInject()`、反射服务与插件注册表移到 Context 的 symbol 键）。
/// 7 个官方连接器 bundle 也都在 alpha.2 发布，升级时的官方插件对齐没有缺口。
/// 集成面八项全存活，位置有挪动：URL 打印 `${entry.label}: ${entry.url}`（web-app lib/index.js:178）/
/// remote.mux（api-gateway lib/index.js:142）/windows-titlebar 与 renderSlot（client-ui 包）/plugin
/// --profile（dsh bin chunk bin-dHuM466v.js:37，原 bin-BZbjGkn1.js；`dsh plugin --profile <名> <pnpm
/// 参数…>` 原样转发）/Set-Cookie（host-webserver lib/index.js 245）/keep-alive 锚点
/// `this.server.listen(` + `this.config.port` 在 dsh-host-webserver lib/index.js line 614 唯一命中
/// （pristine；去掉壳的补丁后上游 744 行与 rc.1 逐行相同，自身仍没有 keepAliveTimeout）——65s 补丁
/// 直接套用。dsh-app-boot `sanitizeProfile(binName, profileDir, bundles)` 签名未变且在导出表
/// （lib/index.js:3418，原 3302）。dsh 主包 `bin` 入口未变（`dsh: lib/bin.js`）。
/// 运行时行为在隔离 home 里实测（系统 Node 24.19.0 起服务）：GET 访问地址 → 303 + Set-Cookie
/// （`dsh-auth-…; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict`）；带 cookie GET / → 200；不带
/// cookie GET / 与升级 remote.mux → 401；带 cookie 升级 /api/remote.mux → 101。启动日志只有访问地址
/// 一行（空 home 与已初始化 home 各两次）。
/// **0.4.1-alpha.1 的上游缺陷已在 alpha.2 修复**：alpha.1 的默认 web profile 每次启动都打印
/// `dsh: warning: 2 entries did not activate`——`approval`（`@deepseek-ai/dsh-user-approval`）报
/// `fiber is pending: missing systemPrompt`，`permission`（`@deepseek-ai/dsh-permission-presets`）随之
/// 等待；后果是提权类工具调用被 fail-closed 拒绝（`SANDBOX_ESCALATION_UNAVAILABLE`）。根因见 alpha.2
/// 的升级指南 `cordis-fiber-inject`：`fiber.inject` 原地修改在首次通知后不再更新服务订阅，「即使新增
/// 的依赖已可用，插件也可能仍在等待」；alpha.2 把它改成只读访问器 + `fiber.setInject()`。alpha.2 在
/// 相同条件下四次启动均无此警告。壳 v0.1.107 从未发布过 alpha.1 基线，没有用户落在那个版本上。
/// 电脑操作：`dsh-cua-windows` 的 npm 包自带 x64 官方 helper（89 文件）。上游 Web 组合的
/// `dsh-web-app/cua.patch.yml` 去掉了 `cua-windows`/`cua-macos` 条目上的 `config: {agentPreset: ptc}`
/// ——原生提供方不再给每个 Agent 注册电脑操作工具，改由预设加载 `@deepseek-ai/dsh-tool-cua`（条目
/// `id: tool-cua`，`config: {exposedTool: cua_run_code}`）；内置的 ptc/standard/cua-mcp 预设自带，
/// 自定义预设要手动加，否则该预设下模型看不到电脑操作工具。`ui-cua` 与 `cua-runtime` 分组的结构、
/// 条目 id、`inject: [cuaEnabled]` 门控都没变（`runtime-group.js` 与 rc.1 逐字节相同），壳的托管块
/// 只留用户自己的设置（见 cua_provider.rs）。上游另移除了内置「创造模式」预设 `preset-cordis`，
/// Web 默认改为智能体模式（对 `preset-cordis` 的覆盖会被跳过并告警）。
/// 上游这一版的其它破坏性变更（主包 docs/upgrade-guide 新增 v0.4.0-rc.2 的 1 份、v0.4.1-alpha.1 的
/// 28 份、v0.4.1-alpha.2 的 1 份指南）：`agentPresets.recompose` 改 `select`、DeepSeekAccount 若干方法
/// 移除、SessionSnapshot 的 `pendingSubmissions` 改为对账后的 inbox、`IWorkspaces` 新增
/// `insideInstallationDirectory` 与 `deleteSession`、本地 shell 提供方改对等依赖、函数插件改为按 effect
/// 调用等——壳都不涉及；用户 profile 里自己的第三方插件（10 个 + dsh-context）经静态扫描也未引用
/// 这些被移除/改名的 API。
/// 发布窗口实测：alpha.2 发布（UTC 01-01 10:23）后约两小时内 npmmirror 对个别子包逐个滞后——
/// 12:29 缺 dsh-session-title、12:34 缺 dsh-workspace（packument 都已列出该版本，安装时才报
/// ETARGET），每次失败会触发镜像按需同步，12:43 整棵树装成。镜像 packument 带
/// `Cache-Control: max-age=300`，同一份 npm 缓存 5 分钟内仍会拿到缺版本的旧元数据。壳的发布窗口
/// 逻辑（同源 30 秒重试一次再换源）在这种情形下同源重试多半无效，靠退到官方源装成。
/// profile 插件：经插件管理页装的官方插件是精确钉版的，新核心会跳过旧版本——核心版本变化时
/// 壳用官方命令把钉在旧核心版本上的官方插件对齐到新核心同版本（align_official_plugins）。
/// Node：dsh 的 engines 是 `^24.22.3 || >=26.13.1`，壳自带 24.19.0，npm 只告警（EBADENGINE）；
/// 0.4.1-alpha.2 的 CLI 在 24.19.0 上实测能跑（--version / web --help / plugin --help / 真启动）。
/// 已知遗留持续：subagent-control `./list-agents` 导出未核（随 rc.2 遗留延续）。
/// 真机冒烟待补，跑通前不宣称已验证。
pub const DSH_VERSION: &str = "0.4.1-alpha.2";
/// 便携 Node 版本（dsh rc.x 的 zstd 要求需要 Node 24）。
const NODE_VERSION: &str = "24.19.0";
/// 固定自带包管理器版本，禁止因系统 pnpm 或 latest 跨大版本而改变安装行为。
const PNPM_VERSION: &str = "10.34.5";
/// 壳已适配的 dsh 最高版本（语义化三元组）。0.1.6-alpha.1 评估（2026-09-09）：
/// 全部 11 个依赖包零 diff——804 commits/78 万行全在其他区域（browser-use/
/// computer-use/ssh/ptc-runtime 新包 + web UI/docs/benchmarks），插件与壳零影响。
/// 0.1.7-alpha.2 真机实证（2026-09-23）：启动/URL token 行/token→cookie/GET /、
/// remote.mux WS（带 cookie 101、无 cookie 401——0.1.6-alpha.2 的静默挂断回归
/// 已在上游修复）、$events/result、--no-open、keep-alive 补丁锚点全部通过。
/// 0.2.0-rc.1 静态核查（2026-09-27，tag dsh-v0.2.0-rc.1）：dsh-* 子包改精确钉版；
/// stdout URL 行/--no-open/remote.mux/Set-Cookie 认证/data-windows-titlebar/
/// renderSlot/plugin--profile 安装命令全部存活；真机冒烟待补。
/// 0.2.0-rc.2 复查（2026-09-28，tag dsh-v0.2.0-rc.2，rc.1→rc.2 共 1022 文件
/// +33K/−6K）：集成面八项全存活；keep-alive 锚点有 0.2.0-rc.1 真机日志实证。
/// 0.2.1-alpha.1 复查（2026-10-04，对照包实测 grep）：75/75 钉版子依赖发布完整
/// （rc.2 式漏发已排除）；集成面八项全存活（见 DSH_VERSION 注释）。
/// 0.2.1-alpha.2 复查（2026-10-09，npm 包 lib/index.js 实测 grep）：集成面八项
/// 全存活；keep-alive 补丁锚点唯一存活——65s 补丁跨此版本直接套用。
/// 0.2.1-alpha.5 复查（2026-10-09，npm 包 lib/index.js 实测 grep）：集成面八项
/// 全存活；keep-alive 补丁锚点唯一存活（line 468）——65s 补丁跨此版本直接套用。
/// 0.2.1-rc.2 复查（2026-10-10，npm 包 lib/index.js 实测 grep）：集成面八项
/// 全存活；keep-alive 补丁锚点唯一存活（line 468）——65s 补丁跨此版本直接套用。
/// 0.2.1-rc.3 复查（2026-10-24，npm 包逐包实测 grep）：78/78 钉版子依赖发布
/// 完整；集成面八项全存活；keep-alive 补丁锚点唯一存活（dsh-host-webserver
/// lib/index.js line 468）——65s 补丁跨此版本直接套用。
/// 0.2.2-alpha.2 复查（2026-10-28，npm 包逐包实测 grep，跨次版本线）：83/83
/// 钉版子依赖发布完整；集成面八项全存活；keep-alive 补丁锚点唯一存活
/// （host-webserver line 468→546，补丁按计数判定）；0.2.1-rc.4 锚点同步存活。
/// 0.2.2-alpha.3 复查（2026-11-03，npm 包逐包实测 grep）：82/82 钉版子依赖
/// 发布完整（仅移除 dsh-cua-bundle）；集成面八项全存活；keep-alive 补丁锚点
/// 唯一存活（line 546 同位）——65s 补丁跨此版本直接套用；subagent-control
/// `./list-agents` 导出仍未恢复（已知遗留见 DSH_VERSION 注释）。
/// 0.2.2-rc.1 复查（2026-11-05，npm 包逐包实测 grep）：82/82 钉版子依赖发布
/// 完整；集成面八项全存活；keep-alive 补丁锚点唯一存活（line 546 同位）。
/// cordis vendor 切正式版 4.1.0（alpha 线 ~4.0.6-alpha.2 退役）——11-03 起
/// alpha.3 真机「服务挂死」的修复候选；主包启动链与 alpha.3 逐字节一致。
/// 0.2.2-rc.2 复查（2026-11-11 源码级：GitHub tag dsh-v0.2.2-rc.2 全量 clone
/// grep；2026-11-12 产物级：npm 到货（挂 next，滞后 GitHub release 约 26h）
/// 逐项 pack 实测）：82/82 钉版子依赖 registry 逐包核验发布完整（90↔90
/// 一对一换血：+dsh-cua-bundle、-dsh-experimental-agent-team-profile）；
/// 集成面八项全存活且与 rc.1 同位（URL 行 web-app lib:162/--no-open
/// lib:164/remote.mux+Set-Cookie client-connection/titlebar/renderSlot/
/// plugin --profile）；keep-alive 锚点 dsh-host-webserver lib:546 唯一命中
/// ——65s 补丁直接套用；cordis vendor 4.1.0 持平。
/// 0.2.2-rc.3 复查（2026-11-17，npm 逐包实测 grep）：83/83 钉版子依赖发布
/// 完整（rc.2 的 82→83，+1 包；挂 next 已 4 天非发布窗口期）；集成面八项
/// 全存活且与 rc.2 同位；keep-alive 锚点唯一命中（host-webserver line 546
/// 同位）——65s 补丁直接套用。
/// 0.2.2-rc.5 复查（2026-11-19，npm 逐包实测 grep）：83/83 钉版子依赖发布
/// 完整（91/83 结构与 rc.3 持平；rc.4 存活约 20h 即被取代）；集成面八项
/// 全存活且与 rc.3 完全同位（前端 dist 哈希名未变，rc.3→rc.5 前端零变化）；
/// keep-alive 锚点唯一命中（line 546 同位）——65s 补丁直接套用。
/// 0.2.3-alpha.2 复查（2026-11-22，跨次版本线 0.2.2→0.2.3，npm 逐包实测
/// grep + 源码级 clone 专查 URL 打印重构）：85/85 钉版子依赖发布完整
/// （93/85 结构，+dsh-cua-mcp/+dsh-timeline/+dsh-session-persistence-sqlite/
/// -dsh-personalized-recommendations）；集成面八项全存活（八项明细见
/// DSH_VERSION 注释）；keep-alive 锚点唯一命中（line 546→620，计数判定）。
/// 0.2.3-alpha.3 复查（2026-11-28，npm 全树安装 640 包逐项 grep）：88/88 钉版
/// 子依赖发布完整（96/88，+read-aloud/+client-ui-connectors/+office-frame-
/// forwarding，零移除）；集成面八项全存活且锚点 line 620 与 alpha.2 同位；
/// sanitizeProfile 签名未变；cua npm 包仍缺原生 exe 但客户端已补 hello 握手
/// （壳侧 stash/restore 跨升级保留自建 exe 同步落地）。DSH_MAX_ADAPTED 维持
/// (0,2,3)。npm 超出此版本时仍拒绝升级并引导先升级应用
/// 本体；DSH_DESKTOP_DSH_VERSION 显式指定视为知情强制。
/// 0.2.3-alpha.4 复查（2026-12-06，隔离安装 652 包逐项 grep + 拆 npm 包 + 两个 tag 的源码
/// 对照）：90/90 钉版子依赖发布完整（98/90，+session-auto-resume/+client-ui-environment，
/// 零移除）；集成面八项全存活且锚点 line 620 与 alpha.3 同位；sanitizeProfile 签名未变。
/// cua-windows 的 npm 包开始自带 x64 官方 helper（net48），管道校验改比较用户 SID，上游
/// 补上了「npm 包缺原生 exe」与「提权宿主连不上共享服务」两个缺口——壳对包自带 helper 的
/// 运行时不再构建、不写 helperPath、不托管共享服务（见 cua_provider.rs）。DSH_MAX_ADAPTED
/// 维持 (0,2,3)。
/// 0.3.0-alpha.1 复查（2026-12-12，跨小版本线 0.2.3→0.3.0：隔离安装 664 包逐项 grep + 与
/// alpha.4 逐文件比对）：91/91 钉版子依赖发布完整（99/91，+sdk-preset/+latest-reminder/
/// +client-ui-exec-host，-deepseek-chat-import/-client-ui-environment）；集成面八项全存活且
/// 锚点与 alpha.4 同位，壳依赖的五个包 lib/ 零差异；sanitizeProfile 签名未变。DSH_MAX_ADAPTED
/// 升到 (0,3,0)。核心变化时官方插件随核心对齐（align_official_plugins）同批落地。
/// 0.3.0-rc.1 复查（2026-12-13，同线预发布 alpha.1→rc.1：隔离安装 815 包逐项 grep + 与已装
/// alpha.1 逐文件比对）：91/91 钉版子依赖发布完整（99/96@deepseek-ai/91，同构；5 个 vendor
/// 范围跟进正式版 cordis ~4.2.0 / schemastery ~3.20.0）；集成面八项全存活且与 alpha.1 同位，
/// 壳依赖的五个包 lib/ 零差异；keep-alive 锚点 pristine line 620 唯一命中（rc.1 自身没有
/// keepAliveTimeout）；sanitizeProfile 签名未变。cua-windows npm 包仍自带 helper（86 文件），
/// 上游把共享服务生命周期改为命名 kill-on-close 作业持有（SharedJob.cs：宿主经 --host-pid
/// 持句柄，宿主退出服务自灭；安全描述符按用户授权，提权/未提权宿主可共存）——「服务残留」
/// 场景自愈，壳 stop_under_dir 退居保险。普通权限冒烟通过（管道 +1292ms、共享服务是启动器
/// 直接子进程）。DSH_MAX_ADAPTED 维持 (0,3,0)。
/// 0.3.0-rc.2 复查（2026-12-15，同线预发布 rc.1→rc.2：隔离安装逐项 grep + 与已装 rc.1 逐文件
/// 比对）：90/90 钉版子依赖发布完整（98/95/90；**上游把 dsh-cua-bundle 移出运行时依赖**——
/// 电脑操作组合包不再随运行时携带，壳启动自检把组合包的条目接管进托管块并摘除失效引用，
/// 见 cua_provider.rs）；集成面八项全存活且与 rc.1 同位，壳依赖的五个包里四个 lib/ 零差异、
/// dsh-app-boot 变 3 文件（sanitizeProfile 挪位，签名未变）；keep-alive 锚点 pristine line
/// 620 唯一命中。cua-windows 包仍自带 helper（86 文件），JS 给启动器加 `--host-pid`（共享
/// 服务由命名作业持有，rc.1 起的机制）。DSH_MAX_ADAPTED 维持 (0,3,0)。「接管」的判断已在
/// rc.3 复查时更正（见下条）。
/// 0.3.0-rc.3 复查（2026-12-16，同线预发布 rc.2→rc.3：两个 registry 各一次隔离安装逐项 grep +
/// 与 rc.2 逐文件比对）：90/90 钉版子依赖发布完整（98/95/90，与 rc.2 同构、零增删；vendor 五包
/// 进到新 patch 位但代码逐字节相同）；集成面八项全存活且与 rc.2 逐行同位，壳依赖的五个包与
/// host-webserver 的 lib/ 零差异；keep-alive 锚点 pristine line 620 唯一命中。cua-windows 包仍自带
/// helper（86 文件；原生 helper 重新构建，JS 未变）。**更正 v0.1.101 的「接管」**：Web 组合自带
/// `cua.patch.yml`，壳写进托管块的条目实为按 id 就地覆盖，其中抄来的 inject 抹掉了上游的
/// `inject: [cuaEnabled]` 门控——启动自检改为把托管块精简为只留用户设置（见 cua_provider.rs）。
/// DSH_MAX_ADAPTED 维持 (0,3,0)。
/// 0.3.0-rc.4 复查（2026-12-17，同线预发布 rc.3→rc.4：两个 registry 各一次隔离安装逐项 grep +
/// 与真机已装的 rc.3 逐文件比对）：90/90 钉版子依赖发布完整（98/95/90，与 rc.3 同构、零增删；
/// vendor 五包与真机版本相同）；集成面八项全存活且与 rc.3 同位，壳依赖的五个包与
/// host-webserver 的 lib/ 零差异（391 个换版本的包里 379 个只改 package.json 的版本号，第三方
/// 只动了 @aws-sdk 一族的 patch 位）；keep-alive 锚点 pristine line 620 唯一命中（host-webserver
/// 上游未变）。dsh 主包 docs 无变化，没有新增升级指南。cua-windows 包仍自带 helper（86 文件；
/// 原生 helper 重新构建，JS 未变）。DSH_MAX_ADAPTED 维持 (0,3,0)。
/// 0.4.0-alpha.1 复查（2026-12-23，跨小版本线 0.3.0→0.4.0：两个 registry 各一次隔离安装逐项 grep +
/// 与真机已装的 rc.4 逐文件比对 + 隔离空 home 起服务实测）：87/87 钉版子依赖发布完整（95/92/87；
/// 依赖表移除 workflow/Ralph/agent-tool-presentation 一族、新增 dsh-progress-updates 等；vendor 五包
/// 换到 alpha 预发布范围，include 代码未变，loader/cordis 只做服务键名规范化）；集成面八项全存活、
/// 位置有挪动（见 DSH_VERSION 注释）；换证（303 + Set-Cookie）、remote.mux 升级（带 cookie 101、
/// 不带 401）实测通过；keep-alive 锚点 pristine line 614 唯一命中。`credentials` 条目成为启动必需项，
/// 无凭据文件时空凭据可启动。中间的 0.3.0-rc.5（只挂 next）被 alpha.1 盖过、未单独适配。
/// **DSH_MAX_ADAPTED 升到 (0,4,0)**。
/// 0.4.0-rc.1 复查（2026-12-28，同线预发布 alpha.1→rc.1：87/87 钉版核验 + 全树 666 包隔离安装
/// 逐项 grep）：依赖表零增零删、92 包纯版本 bump、vendor 五包转正式版（cordis ~4.3.0 等）；
/// 集成面八项全存活且与 alpha.1 同位（keep-alive 锚点 pristine line 614 唯一命中）；
/// sanitizeProfile 签名未变；cua 官方 helper 照常携带（新增 dsh-app-cast-helper.exe）。
/// 中间的 alpha.2/alpha.3 被跳过、未单独适配。DSH_MAX_ADAPTED 维持 (0,4,0)。
/// 0.4.1-alpha.1 复查（2027-01-01，跨小版本线 0.4.0→0.4.1：两个 registry 的 packument 逐包核验 +
/// 各一次隔离安装逐项 grep + 与真机已装的 rc.1 逐文件比对 + 隔离 home 起服务实测）：88/88 钉版
/// 子依赖发布完整（96/93/88；依赖表零移除、新增 dsh-tool-cua；vendor 五包换到 alpha 预发布范围，
/// include 代码未变，cordis/loader 改的是 fiber 生命周期 API）；集成面八项全存活、位置有挪动；
/// 换证（303 + Set-Cookie）与 remote.mux 升级（带 cookie 101、不带 401）实测通过；keep-alive
/// 锚点 pristine line 614 唯一命中（host-webserver 上游未变）。**上游缺陷**：默认 web profile 每次启动
/// `approval` 与 `permission` 两个条目都不激活（`fiber is pending: missing systemPrompt`），rc.1 无此
/// 现象；后果是提权类工具调用被 fail-closed 拒绝（`SANDBOX_ESCALATION_UNAVAILABLE`），常规调用不受
/// 影响——壳不绕过。中间的 0.4.0-rc.2（挂 latest/next）未单独适配。
/// **DSH_MAX_ADAPTED 升到 (0,4,1)**。这一版只做了本地提交（8f298bf）、没有发布：发布出去等于让
/// 升级入口指向这个带缺陷的 alpha.1，决定留给用户；同日上游出了 alpha.2，见下条。
/// 0.4.1-alpha.2 复查（2027-01-01，同线预发布 alpha.1→alpha.2：两个 registry 的 packument 逐包核验 +
/// 各一次隔离安装逐项 grep + 与真机已装的 rc.1 逐文件比对 + 隔离 home 起服务实测）：88/88 钉版
/// 子依赖发布完整（96/93/88，依赖表与 alpha.1 同构、零增删；vendor 五包从 -alpha.1 范围到 -alpha.3，
/// include 代码仍未变）；集成面八项全存活（URL 打印 web-app lib:178、sanitizeProfile 3418）；
/// 换证与 remote.mux 升级实测通过；keep-alive 锚点 pristine line 614 唯一命中。**alpha.1 的条目
/// 不激活缺陷已修**（上游指南 cordis-fiber-inject：`fiber.inject` 改只读 + `setInject()`），alpha.2
/// 在空 home 与已初始化 home 各启动两次，日志只有访问地址一行。上游新增 1 份指南，用户 profile 里
/// 自己的插件未引用它点名的 API。镜像对刚发布的版本逐包滞后约两小时（见 DSH_VERSION 注释）。
/// DSH_MAX_ADAPTED 维持 (0,4,1)。
const DSH_MAX_ADAPTED: (u64, u64, u64) = (0, 4, 1);

/// ⚠️ 运行时升级纪律（真实事故两次，教训见 docs/lessons/2026-09-15-runtime-upgrade-whilst-running.md）：
/// **执行 npm install 升级运行时前，必须确认用户已关闭 dsh-desktop 应用。**
/// 绝不在应用可能正在运行时热替换运行时文件——旧壳 guard 会拦 0.1.6 导致打不开。
///
/// 壳已适配的 dsh 最高版本三元组（supervisor 启动预检用）。
pub fn max_adapted() -> (u64, u64, u64) {
    DSH_MAX_ADAPTED
}

/// 解析语义化版本三元组（忽略 `-rc.x`/`-alpha.x`/`+build` 等后缀；解析失败返回 None）。
/// supervisor 启动预检复用，故公开。
pub fn version_triple_public(v: &str) -> Option<(u64, u64, u64)> {
    version_triple(v)
}

/// 解析语义化版本三元组（忽略 `-rc.x`/`-alpha.x`/`+build` 等后缀；解析失败返回 None）。
fn version_triple(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.split(['-', '+']).next()?.split('.');
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ))
}

/// 拆出版本的预发布段（`-` 后、`+build` 前；无则 None）。
fn prerelease_of(v: &str) -> Option<&str> {
    v.split_once('-').map(|(_, rest)| rest.split('+').next().unwrap_or(rest))
}

/// 预发布标识符比较：纯数字按数值且小于字母标识符，其余按 ASCII（语义化规范 §11）。
fn cmp_prerelease_ident(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

/// 预发布段比较：无预发布（正式版）> 有预发布；有则逐标识符，前缀短者小。
fn cmp_prerelease(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a, b) {
        (None, None) => Equal,
        (None, Some(_)) => Greater,
        (Some(_), None) => Less,
        (Some(x), Some(y)) => {
            let mut xi = x.split('.');
            let mut yi = y.split('.');
            loop {
                match (xi.next(), yi.next()) {
                    (None, None) => return Equal,
                    (None, Some(_)) => return Less,
                    (Some(_), None) => return Greater,
                    (Some(p), Some(q)) => {
                        let ord = cmp_prerelease_ident(p, q);
                        if ord != Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

/// 预发布感知的完整版本比较（升级通道择新用；`version_triple` 会把 alpha/rc 抹平，
/// 无法区分 0.1.2-alpha.5 与 0.1.2-rc.1 谁新——真实故障：latest 已是 rc.1 而通道逻辑
/// 把 alpha 用户锁死在 alpha.5）。解析失败的版本对按相等处理（调用方容忍）。
pub fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (version_triple(a), version_triple(b)) {
        (Some(x), Some(y)) => {
            let ord = x.cmp(&y);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            cmp_prerelease(prerelease_of(a), prerelease_of(b))
        }
        _ => std::cmp::Ordering::Equal,
    }
}

/// 便携 node 可执行目录（PATH 前置用）。从 node_exe() 的父目录推导——
/// Windows 便携发行版 node.exe/npm.cmd 在顶层，Unix 在 bin/ 下，两者都正确。
fn portable_node_bin_dir() -> PathBuf {
    runtime::node_exe()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                runtime::runtime_root().join("node")
            } else {
                runtime::runtime_root().join("node").join("bin")
            }
        })
}

/// 给命令前置便携 node 可执行目录到 PATH（Unix 的 npm 脚本用 `#!/usr/bin/env node`
/// 找解释器；Windows 的 npm 生命周期脚本（koffi/node-pty 的 `cmd /c node …`）同样
/// 靠 PATH 找 node——npm 7+ 已移除 scripts-prepend-node-path，不再自动补）。
/// （真实故障 2026-09-16：Windows 曾误前置 `node\bin`——不存在的目录，无系统 Node
/// 的新机器上 koffi 安装脚本解析不到 node，`npm install` 退出码 1，首启自愈失败；
/// 有系统 Node 的机器被 PATH 兜底掩盖。）
/// 由 npm_command 统一调用（调用方不再自行前置）。
fn prepend_node_path(c: &mut Command) {
    let node_bin = portable_node_bin_dir();
    let sep = if cfg!(windows) { ";" } else { ":" };
    let sys = std::env::var("PATH").unwrap_or_default();
    c.env("PATH", format!("{}{}{}", node_bin.display(), sep, sys));
}

/// Node 发行版平台标签（win-x64 / darwin-arm64 / darwin-x64 / linux-x64 / linux-arm64）。
fn node_platform_tag() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("win-x64"),
        ("macos", "aarch64") => Ok("darwin-arm64"),
        ("macos", "x86_64") => Ok("darwin-x64"),
        ("linux", "x86_64") => Ok("linux-x64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        (os, arch) => Err(format!("暂不支持的平台 {os}-{arch}")),
    }
}

/// Node 发行版压缩包文件名（win 为 zip，mac 为 tar.gz，linux 为 tar.xz）。
fn node_archive_name() -> Result<String, String> {
    let tag = node_platform_tag()?;
    let ext = if cfg!(windows) {
        "zip"
    } else if cfg!(target_os = "macos") {
        "tar.gz"
    } else {
        "tar.xz"
    };
    Ok(format!("node-v{NODE_VERSION}-{tag}.{ext}"))
}

/// 解压后 Node 顶层目录名（不含扩展名）。
fn node_inner_dir() -> Result<String, String> {
    Ok(format!("node-v{NODE_VERSION}-{}", node_platform_tag()?))
}

fn node_mirror_urls() -> Vec<String> {
    let Ok(name) = node_archive_name() else {
        return vec![];
    };
    let mut urls = vec![format!("https://npmmirror.com/mirrors/node/v{NODE_VERSION}/{name}")];
    if let Ok(custom) = std::env::var("DSH_DESKTOP_NODE_MIRROR") {
        urls.insert(0, format!("{custom}/v{NODE_VERSION}/{name}"));
    }
    urls.push(format!("https://nodejs.org/dist/v{NODE_VERSION}/{name}"));
    urls
}

fn npm_registry() -> Vec<String> {
    match std::env::var("DSH_DESKTOP_NPM_REGISTRY") {
        Ok(r) if !r.is_empty() => vec![format!("--registry={r}")],
        _ => vec![
            "--registry=https://registry.npmmirror.com".to_string(),
            "--registry=https://registry.npmjs.org".to_string(),
        ],
    }
}

/// 升级、查询与安装始终使用同一自有运行时根（安装版数据目录或 USB Data）。
fn active_root() -> PathBuf {
    runtime::ready_root().unwrap_or_else(|| runtime::runtime_root())
}

/// 便携运行时中的 npm 可执行入口（Windows 为 npm.cmd，Unix 为 bin/npm）。
fn npm_tool() -> Option<PathBuf> {
    let npm = active_root().join("node").join(if cfg!(windows) {
        "npm.cmd"
    } else {
        "bin/npm"
    });
    npm.exists().then_some(npm)
}

/// 读取便携运行时中已安装的 dsh 版本（package.json 的 version 字段）。
pub fn installed_dsh_version() -> Option<String> {
    let pj = active_root()
        .join("node")
        .join(if cfg!(windows) { "node_modules" } else { "lib/node_modules" })
        .join("@deepseek-ai")
        .join("dsh")
        .join("package.json");
    let text = std::fs::read_to_string(pj).ok()?;
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()?
        .get("version")?
        .as_str()
        .map(String::from)
}

/// npm/pnpm/Node 失败时的用户可见摘要：优先取报错行（含 error / code: / errno /
/// syscall 的非空行）前 3 条，没有则取末尾 3 行；整体截断到 400 字符。
///
/// 此前兜底文案只有「npm 退出码非零（详见日志）」，而真正的错误码就在输出里
/// （2026-12-02 实机：未提权启动时 npm 写 cache\npm 被拒，界面上看不到 EPERM）。
/// 也不能只取末尾几行：Node 未捕获异常的要点在首行，末尾只有 path / `}` / 版本号。
pub(crate) fn failure_summary(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let looks_like_error = |l: &str| {
        let s = l.to_ascii_lowercase();
        s.contains("error") || s.contains("code:") || s.contains("errno") || s.contains("syscall")
    };
    let mut picked: Vec<&str> = lines.iter().copied().filter(|l| looks_like_error(l)).take(3).collect();
    if picked.is_empty() {
        picked = lines.iter().rev().take(3).rev().copied().collect();
    }
    let mut s = picked.join(" | ");
    if s.chars().count() > 400 {
        s = s.chars().take(400).collect::<String>() + "…";
    }
    if s.is_empty() {
        s = "无输出".to_string();
    }
    s
}

/// 文本里是否出现「文件访问被拒」的错误码（EPERM / EACCES）。只识别错误码，不猜来源。
///
/// EBUSY 不在其中：那是「文件正被别的进程占用」，不是写入被拒——2026-12-12 真机以管理员
/// 身份运行，托盘升级 0.2.3-alpha.4 → 0.3.0-alpha.1 仍报 EBUSY，界面却照这句去提示提权。
pub(crate) fn is_access_refused(text: &str) -> bool {
    text.contains("EPERM") || text.contains("EACCES")
}

/// 文本里是否出现「文件被进程占用」的错误码（EBUSY: resource busy or locked）。
pub(crate) fn is_file_in_use(text: &str) -> bool {
    text.contains("EBUSY")
}

/// npm 失败时的用户可见文案：摘要，外加按错误码给的提示（文件被占用 / 访问被拒 / 不提示）。
/// 「提权后写入正常」是 2026-12-02 在一台机器上实测到的（未提权时应用自带 Node 写任何
/// 路径被拒，提权后官方安装命令成功），拒绝的来源未查明——所以只说「可先尝试」。
fn npm_failure_text(text: &str) -> String {
    let summary = failure_summary(text);
    if is_file_in_use(&summary) {
        format!(
            "npm 退出码非零：{summary}。运行时文件正被某个进程占用（不是写入被拒，提权对这个错\
             无效）。壳会先停掉本应用运行时里的电脑操作后端进程；仍报这个错时，请完全退出 \
             DSH Desktop（连同托盘图标）后重新打开再试"
        )
    } else if is_access_refused(&summary) {
        format!(
            "npm 退出码非零：{summary}。应用内写文件被拒时可先尝试以管理员身份运行 DSH Desktop\
             （拒绝的来源未查明）"
        )
    } else {
        format!("npm 退出码非零：{summary}")
    }
}

/// 改写运行时目录（npm 装包、整个删掉重装 Node）之前调用：先停掉从这棵树里跑起来的官方电脑
/// 操作 helper 并等它退出。它的 exe 就在这棵树里，不停掉的话 npm 挪目录、删目录都会撞上
/// 「文件被占用」——2026-12-12 真机：dsh 0.2.3-alpha.4 的共享服务在 dsh 服务停了之后还留着
/// （经 Explorer 拉起，落在壳的进程树之外），以管理员身份升级到 0.3.0-alpha.1 连报两次
/// `EBUSY: resource busy or locked, rename`。停不下来就别往下走：npm 反正会失败，还要白等几分钟。
fn stop_runtime_helpers(node_dir: &Path, why: &str) -> Result<(), String> {
    let (_, alive) = crate::cua_shared_service::stop_under_dir(node_dir, why);
    if alive.is_empty() {
        return Ok(());
    }
    Err(format!(
        "运行时目录里的官方电脑操作进程没能停下（pid {}），它占着的文件没法改写。请完全退出 \
         DSH Desktop（连同托盘图标）后重新打开再试",
        alive.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
    ))
}

/// 所有平台使用自带 Node + npm-cli.js，配置与缓存收进应用目录，不回退系统 npm。
/// PATH 前置便携 node 目录在此集中完成（npm 生命周期脚本靠 PATH 找 node，见
/// prepend_node_path），调用方不再自行前置。
///
/// v0.1.93 曾在这里加过「写探测 + 影子 Node」：探测到 node.exe 写入被拒，就把 exe 拷到
/// node-toolchain\ 再用副本跑 npm。v0.1.94 删除。删除时的依据（那个写入拒绝只在诊断
/// shell 里出现）是错的；后来查实的规律（2026-12-02，按进程写下的文件所有者核对）：
/// 在用户那台机器上，**未提权**运行的进程里应用自带 `node\node.exe` 写任何路径都被拒
/// （EPERM，errno -4048），**提权**后正常。普通权限启动一律被拒——应用日志 09-25 的
/// 55 次 npm EPERM、12-01 22:38/23:02、12-02 06:58；提权运行全部正常——12-01 19:54
/// 已安装应用的自愈补装、12-02 06:59 官方安装，它们写下的文件所有者都是
/// BUILTIN\Administrators，且该用户的应用一直以管理员身份运行。来源不明。
/// 影子 Node 只能让 npm 这一步在普通权限下跑通；服务进程本身（同一个 node.exe）在普通
/// 权限下照样写不了，所以它从未让普通权限下的应用可用，对提权运行的用户也用不上。
fn npm_command() -> Result<Command, String> {
    let node = suite_node_exe()?;
    let cli = runtime::portable_npm_cli_js().ok_or("应用自带 npm 不完整，请修复运行环境")?;
    let mut cmd = Command::new(node);
    cmd.arg(cli);
    runtime::configure_command(&mut cmd)?;
    prepend_node_path(&mut cmd);
    Ok(cmd)
}


/// 查询失败的错误文案（纯函数便于单测）：保留 npm stderr 头部 3 行（`code/syscall/
/// path` 就在最前）。此前整段被丢弃，npm 一旦非零退出就只能看到裸「退出码非零」，
/// 实机故障无从诊断。
fn format_query_failure(tag: &str, stderr: &str) -> String {
    let head: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    if head.is_empty() {
        format!("npm view {tag} 退出码非零")
    } else {
        format!("npm view {tag} 退出码非零：{}", head.join(" ｜ "))
    }
}

/// 查询 npm registry 上 @deepseek-ai/dsh 指定 dist-tag 的版本。
fn dist_tag_version(tag: &str) -> Result<String, String> {
    let mut last_err = String::new();
    for registry in npm_registry() {
        let mut c = npm_command()?;
        c.args(["view", "@deepseek-ai/dsh", &format!("dist-tags.{tag}")]).arg(&registry);
        match no_window(&mut c).output() {
            Ok(o) if o.status.success() => {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !v.is_empty() {
                    return Ok(v);
                }
                last_err = "registry 返回空版本".into();
            }
            Ok(o) => {
                // stderr 全文落日志 + 头部摘要进错误文案：此前整段丢弃，
                // 此前失败时 stderr 整段丢弃，只剩裸「退出码非零」，无从诊断
                let err = readable_output(&o.stderr);
                if let Some(mut log) = runtime::open_log_append() {
                    use std::io::Write;
                    let _ = writeln!(
                        log,
                        "[npm] view dist-tags.{tag} 失败（{registry}）：{}",
                        err.trim()
                    );
                }
                last_err = format_query_failure(tag, &err);
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!("查询最新版本失败：{last_err}（可设置 DSH_DESKTOP_NPM_REGISTRY）"))
}

/// 从 dist-tags JSON（registry `/-/package/<pkg>/dist-tags` 端点形态：扁平
/// string→string 对象）提取指定 tag 的版本；解析失败或无此 tag 返回 None。
fn extract_dist_tag(json: &str, tag: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .get(tag)?
        .as_str()
        .map(String::from)
}

/// dist-tag 的 HTTP 直查兜底：registry 的 `/-/package/@deepseek-ai%2Fdsh/dist-tags`
/// 端点零认证，curl 直取（下载/解压同款系统工具链，零新依赖）。npm 查询整体不可用时
/// （三个 tag 两个源全败，例如 npm 写自身缓存被拒）查询仍可用——「查最新版本」本来
/// 就不需要写 node_modules，不该被 npm 的写入问题拖死。
fn http_dist_tag(tag: &str) -> Result<String, String> {
    let urls = [
        "https://registry.npmmirror.com/-/package/@deepseek-ai%2Fdsh/dist-tags",
        "https://registry.npmjs.org/-/package/@deepseek-ai%2Fdsh/dist-tags",
    ];
    let mut last_err = String::new();
    for (i, url) in urls.iter().enumerate() {
        let dest_dir = active_root().join("cache").join("tmp");
        if let Err(e) = std::fs::create_dir_all(&dest_dir) {
            return Err(format!("缓存临时目录无法创建（{}）：{e}", dest_dir.display()));
        }
        let dest = dest_dir.join(format!("dsh-dist-tags-{i}.json"));
        match download(url, &dest) {
            Ok(()) => match std::fs::read_to_string(&dest) {
                Ok(text) => match extract_dist_tag(&text, tag) {
                    Some(v) if !v.is_empty() => return Ok(v),
                    _ => last_err = format!("{url} 返回体中无 {tag} tag"),
                },
                Err(e) => last_err = format!("{url} 响应读取失败：{e}"),
            },
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 升级目标版本：DSH_DESKTOP_DSH_VERSION 显式指定优先；否则查询 alpha/latest/next
/// 三个 dist-tag 取**较高**者（预发布感知比较，cmp_versions）。旧逻辑「装了 alpha 就只跟
/// alpha tag」是为防「升级按钮变降级」（latest 曾指向旧稳定线），但 latest 反超 alpha
/// 时形成死锁——真实故障：用户被锁死 0.1.2-alpha.5，npm latest 已是 0.1.2-rc.1，插件
/// 生态按 rc.1 构建，升级按钮永远提示「已是最新」。单 tag 查询失败时用另一个兜底。
fn target_version() -> Result<String, String> {
    if let Ok(v) = std::env::var("DSH_DESKTOP_DSH_VERSION") {
        if !v.is_empty() {
            // 钉版生效必须可见（2026-11-30 实机：用户按历史建议设过用户级
            // DSH_DESKTOP_DSH_VERSION=0.2.2-rc.1，升级按钮此后每次都「已是最新」，
            // 日志零痕迹，钉了一周无人知晓）
            upgrade_log(&format!("钉版生效：DSH_DESKTOP_DSH_VERSION=v{v}（忽略 npm 查询）"));
            return Ok(v);
        }
    }
    let mut last_err = String::new();
    let mut best: Option<String> = None;
    // next tag：预发布候选的常规发布位（2026-09-11 实测 0.1.5-rc.2 只挂在 next，
    // 漏扫会让升级目标停在 rc.1）
    for tag in ["alpha", "latest", "next"] {
        match dist_tag_version(tag) {
            Ok(v) => {
                let is_newer = best
                    .as_deref()
                    .map_or(true, |cur| cmp_versions(&v, cur) == std::cmp::Ordering::Greater);
                if is_newer {
                    best = Some(v);
                }
            }
            Err(e) => last_err = e,
        }
    }
    if best.is_none() {
        // npm 查询整体不可用——查询与 npm 解耦：registry dist-tags 端点 curl 直取。
        // 此前三 tag 两源全败就只剩裸「退出码非零」，升级功能整体瘫痪
        if let Some(mut log) = runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[upgrade] npm 查询失败（{last_err}），走 HTTP dist-tags 兜底");
        }
        let mut http_err = String::new();
        for tag in ["alpha", "latest", "next"] {
            match http_dist_tag(tag) {
                Ok(v) => {
                    let is_newer = best
                        .as_deref()
                        .map_or(true, |cur| cmp_versions(&v, cur) == std::cmp::Ordering::Greater);
                    if is_newer {
                        best = Some(v);
                    }
                }
                Err(e) => http_err = e,
            }
        }
        if let Some(v) = best.as_ref() {
            if let Some(mut log) = runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[upgrade] HTTP 兜底查询成功：目标 v{v}");
            }
        }
        if best.is_none() && !http_err.is_empty() {
            last_err = format!("{last_err}；HTTP 兜底也失败：{http_err}");
        }
    }
    best.ok_or(last_err)
}

/// 安装指定版本的 dsh 到活动便携运行时（输出落日志）。
/// 发布窗口期容错（2026-09-29 0.2.0-rc.2 真实故障）：上游把 dist-tag 切到新版本时
/// 74 个精确钉版的 @deepseek-ai/* 子依赖是逐个发布的——窗口期内主包可解析、子包
/// 404（ETARGET），npmmirror 与官方源先后各缺一个不同子包，10 秒内两连败即放弃，
/// 用户只看到裸「npm 退出码非零」。识别该特征后同一源间隔 30 秒重试一次（覆盖
/// CDN/镜像秒级不一致），仍失败再换源；完整发布窗口（数十分钟）靠可读报错引导
/// 用户稍后重试，不做长阻塞等待。
fn npm_install_dsh(version: &str) -> Result<(), String> {
    let mut last_err = String::new();
    for registry in npm_registry() {
        for attempt in 0..2 {
            match npm_install_dsh_once(version, &registry) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let retry = attempt == 0 && is_publish_window_error(&e);
                    last_err = e;
                    if !retry {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(30));
                }
            }
        }
    }
    Err(format!("DSH v{version} 安装失败：{last_err}"))
}

/// 已装的便携 dsh 是否接受 `--no-open`：读 `@deepseek-ai/dsh-web-app` 包里的源码，不起进程。
///
/// 防 npmmirror 镜像滞后返回缺该 flag 的旧 tarball（2026-09 真实故障：装到 alpha.4 但无
/// --no-open）。2026-12-12 之前是起一个 `dsh web --help` 看输出，15 秒不退按「支持」放行。
/// 那条命令也走完整 compose，在一台实机上从不结束：应用日志里「web --help 探测 15 秒未退出」
/// 自 11-06 起出现 54 次，每次启动两条（resolve_launch 与 spawn 各探一次）——每次启动白等
/// 30 秒，这项自愈在那台机器上也从未真正判定过（同一运行时在空 home 里不到一秒就退出）。
/// 选项定义就在包里（0.3.0-alpha.1 是 `lib/startup.js` 的 `.option("--no-open", …)`），读文件
/// 即可：启动器自己解析的就是这份代码；也不再有「探测进程顺带 compose、改写 profile」的副作用，
/// 更不会卡住启动（2026-11-05 就为它加过 15 秒超时：compose 的写入被环境拦截时，`.output()`
/// 同步等待的壳整卡在这一行）。
///
/// 读不到（运行时没就绪、包不在、`lib` 下没有可读的 JS 源码）按「支持」：无从判断时不触发重装。
pub fn web_supports_no_open() -> bool {
    let Some(package) = runtime::dsh_package_dir() else {
        return true;
    };
    // 与 bundled_helper_exe 同一顺序：嵌套在 dsh 包自己的 node_modules 下的那份优先（Node 解析时
    // 它先于平铺在 @deepseek-ai 下的那份），这个位置没有可读的源码再看另一种布局
    let hoisted = package
        .parent()
        .and_then(Path::parent)
        .map(|modules| modules.join("@deepseek-ai").join("dsh-web-app"));
    for dir in [Some(package.join("node_modules").join("@deepseek-ai").join("dsh-web-app")), hoisted]
        .into_iter()
        .flatten()
    {
        match package_mentions_no_open(&dir.join("lib")) {
            Some(found) => return found,
            None => continue,
        }
    }
    true
}

/// `dsh-web-app` 包的 `lib` 目录下有没有 JS 源码提到 `--no-open`。不认固定文件名：选项定义
/// 挪了位置照样看得到，免得上游重构一次、壳就误判成「不支持」而每次启动都重装。不钻进
/// 包自己的 node_modules（依赖里碰巧提到这个字符串不算数）。一份源码都没读到返回 None。
pub(crate) fn package_mentions_no_open(lib: &Path) -> Option<bool> {
    let mut seen = false;
    let mut stack = vec![lib.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                if entry.file_name() != "node_modules" {
                    stack.push(path);
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.ends_with(".js") && !name.ends_with(".mjs") && !name.ends_with(".cjs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            seen = true;
            if text.contains("--no-open") {
                return Some(true);
            }
        }
    }
    seen.then_some(false)
}

/// 强制从官方源重装基线 dsh（镜像包不完整时的自愈手段）。
pub fn force_reinstall_official() -> Result<(), String> {
    npm_install_dsh_once(DSH_VERSION, "--registry=https://registry.npmjs.org")
}

/// 把捕获的子进程输出原样补写进日志（此前直接 Stdio 继承tee，因需解析内容改为捕获）。
fn tee_bytes(log: &mut Option<std::fs::File>, bytes: &[u8]) {
    if let Some(f) = log.as_mut() {
        use std::io::Write;
        let _ = f.write_all(bytes);
    }
}

fn npm_install_dsh_once(version: &str, registry: &str) -> Result<(), String> {
    let node_dir = active_root().join("node");
    let mut log = runtime::open_log_append();
    if let Some(f) = log.as_mut() {
        use std::io::Write;
        let _ = writeln!(f, "[npm] registry={registry} target={version}");
    }
    // 先停掉从这棵树里跑起来的官方电脑操作 helper：它的 exe 就在 npm 要改写的目录里，
    // 留着就是 EBUSY（见 stop_runtime_helpers）
    stop_runtime_helpers(&node_dir, "npm 改写运行时之前")?;
    stash_cua_native();
    let mut c = npm_command()?;
    c.args(["install", "-g", &format!("@deepseek-ai/dsh@{version}"), "--prefix"])
        .arg(&node_dir)
        .arg(registry);
    // 捕获输出再落日志：要解析 allow-scripts 拦截清单，直接 Stdio 继承拿不到内容
    let result = no_window(&mut c).output();
    if let Ok(o) = &result {
        tee_bytes(&mut log, &o.stdout);
        tee_bytes(&mut log, &o.stderr);
    }
    match result {
        Ok(o) if o.status.success() => {
            // npm 11.16+ 对未在 allowScripts 策略内的依赖安装脚本告警、npm 12 起默认拦截：
            // koffi/node-pty 等原生模块缺构建脚本要到运行时才炸，解析拦截清单立即补跑。
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let skipped = parse_allow_scripts_skipped(&text);
            if !skipped.is_empty() {
                if let Err(e) = rerun_blocked_install_scripts(&skipped) {
                    // 补跑失败不阻断启动：多数关键包自带 prebuild，服务仍可起；留证日志
                    if let Some(f) = log.as_mut() {
                        use std::io::Write;
                        let _ = writeln!(f, "[warn] 安装脚本补跑失败（原生模块可能不可用）: {e}");
                    }
                }
            }
            restore_cua_native();
            Ok(())
        }
        Ok(o) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            Err(diagnose_etarget_failure(&text)
                .unwrap_or_else(|| npm_failure_text(&text)))
        }
        Err(e) => {
            // spawn 失败此前静默返回：进程根本没起，日志里没有任何痕迹
            if let Some(f) = log.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "[npm] 进程启动失败：{e}");
            }
            Err(e.to_string())
        }
    }
}

/// 从 npm 输出解析「安装脚本被 allow-scripts 策略跳过」的包名清单。
/// 真实输出形态：
/// ```text
/// npm warn allow-scripts 5 packages have install scripts not yet covered by allowScripts:
/// npm warn allow-scripts   @deepseek-ai/dsh-subprocess-local@0.1.2-rc.1 (postinstall: node scripts/ensure-spawn-helper.mjs)
/// npm warn allow-scripts   koffi@3.2.1 (install: node ./cnoke.cjs -P . -D src/koffi --prebuild --release)
/// ```
/// 只取 `包名@版本` 条目行，头部统计行与建议行忽略；同名去重保序。
fn parse_allow_scripts_skipped(output: &str) -> Vec<String> {
    const MARKER: &str = "npm warn allow-scripts";
    let mut names: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some(idx) = line.find(MARKER) else { continue };
        let rest = line[idx + MARKER.len()..].trim();
        if rest.is_empty()
            || rest.contains("packages have install scripts")
            || rest.starts_with("Run `npm")
        {
            continue;
        }
        let token = rest.split_whitespace().next().unwrap_or("");
        // `name@version`：scope 包名本身含 @（@deepseek-ai/dsh@1.0.0），取最后一个 @ 剥版本
        if let Some(at) = token.rfind('@') {
            if at > 0 {
                let name = &token[..at];
                if !name.is_empty() && !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

/// 发布窗口期诊断文案的固定前缀（is_publish_window_error 靠它识别，二者必须同步改）。
const PUBLISH_WINDOW_PREFIX: &str = "上游发布未完整同步";

/// 从 npm install 失败输出中识别 ETARGET（依赖版本不存在）并生成可操作诊断。
/// 真实输出形态（2026-09-29 0.2.0-rc.2 发布窗口期实测）：
/// ```text
/// npm error code ETARGET
/// npm error notarget No matching version found for @deepseek-ai/dsh-typert-protocol@0.2.0-rc.2.
/// ```
/// 上游切 dist-tag 时 74 个精确钉版子依赖逐个发布，窗口期内两个 registry 各缺
/// 不同子包。命中返回以 PUBLISH_WINDOW_PREFIX 开头的诊断；未命中返回 None（调用方
/// 维持原通用报错）。
fn diagnose_etarget_failure(output: &str) -> Option<String> {
    const MARKER: &str = "No matching version found for ";
    let mut missing: Vec<&str> = Vec::new();
    for line in output.lines() {
        let Some(idx) = line.find(MARKER) else { continue };
        let spec = line[idx + MARKER.len()..]
            .trim_end_matches(['.', '。', '，', ' ', '\r']);
        if !spec.is_empty() && !missing.contains(&spec) {
            missing.push(spec);
        }
    }
    if missing.is_empty() {
        return None;
    }
    // status 文案空间有限：超过 3 个只列前 3 个 + 计数
    let shown = if missing.len() > 3 {
        format!("{} 等 {} 个", missing[..3].join("、"), missing.len())
    } else {
        missing.join("、")
    };
    Some(format!(
        "{PUBLISH_WINDOW_PREFIX}（ETARGET：{shown} 在该 registry 暂缺）。上游已切换 dist-tag 而部分子依赖尚未发布或未同步：请 10-30 分钟后在托盘重试「升级 DSH 运行时」；若长时间持续失败，说明上游该版本发布残缺（如 2026-09-29 0.2.0-rc.2 漏发 dsh-client-ui-settings-account@rc.2），可继续使用当前版本等上游修复，或设环境变量 DSH_DESKTOP_DSH_VERSION 固定可用版本"
    ))
}

/// 发布窗口期错误识别（npm_install_dsh 重试判定用）。诊断文案由
/// diagnose_etarget_failure 生成、以固定前缀开头；通用报错（裸 npm 退出码非零、
/// 网络错误等）一律返回 false，不触发重试。
fn is_publish_window_error(e: &str) -> bool {
    e.starts_with(PUBLISH_WINDOW_PREFIX)
}

/// npm 拦截了依赖安装脚本时补跑：`npm rebuild -g <pkgs> --allow-scripts=…` 显式执行
/// 被拦截包的 install 脚本（rebuild 就是「对已装树补跑脚本」的官方通道，且仅在本函数
/// 被调用的前提——npm 输出里出现了 allow-scripts 警告——下才走，该配置必然被识别）。
fn rerun_blocked_install_scripts(skipped: &[String]) -> Result<(), String> {
    let node_dir = active_root().join("node");
    let mut log = runtime::open_log_append();
    let mut c = npm_command()?;
    c.arg("rebuild").arg("-g").args(skipped.iter().map(String::as_str));
    c.arg(format!("--allow-scripts={}", skipped.join(",")));
    c.arg("--prefix").arg(&node_dir);
    let result = no_window(&mut c).output();
    if let Ok(o) = &result {
        tee_bytes(&mut log, &o.stdout);
        tee_bytes(&mut log, &o.stderr);
    }
    match result {
        Ok(o) if o.status.success() => {
            if let Some(f) = log.as_mut() {
                use std::io::Write;
                let _ = writeln!(
                    f,
                    "[自愈] 已补跑 {} 个被 allow-scripts 拦截的安装脚本: {}",
                    skipped.len(),
                    skipped.join(",")
                );
            }
            Ok(())
        }
        Ok(_) => Err("npm rebuild 退出码非零（详见日志）".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// 下载单个文件：优先 curl（各平台自带），Windows 用 PowerShell、Unix 用 wget 兜底。
fn download(url: &str, dest: &PathBuf) -> Result<(), String> {
    let mut c = if cfg!(windows) {
        Command::new("curl.exe")
    } else {
        Command::new("curl")
    };
    c.args(["-L", "--fail", "--connect-timeout", "20", "-o"]);
    c.arg(dest);
    c.arg(url);
    if matches!(no_window(&mut c).status(), Ok(s) if s.success()) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let mut p = Command::new("powershell");
        p.args(["-NoProfile", "-Command", &format!(
            "Invoke-WebRequest -Uri '{}' -OutFile '{}'",
            url,
            dest.display()
        )]);
        if matches!(no_window(&mut p).status(), Ok(s) if s.success()) {
            return Ok(());
        }
    }
    #[cfg(unix)]
    {
        let mut w = Command::new("wget");
        w.args(["-q", "--timeout=30", "-O"]).arg(dest).arg(url);
        if w.status().map(|s| s.success()).unwrap_or(false) {
            return Ok(());
        }
    }
    Err(format!("下载失败 ({url})"))
}

/// 自愈入口（锁内调用）：由 supervisor 在 bootstrap_runtime 返回 NEED_AUTO_REPAIR 时触发。
/// 与 install_runtime 共享安装逻辑，但不取 restarting 闸锁（调用方已持锁）。
pub fn ensure_runtime_locked(app: &tauri::AppHandle) -> Result<(), String> {
    install_runtime_inner(app)
}

/// 凭证文件权限自愈（POSIX）：dsh 0.1.3+ 的 credentials-local 对
/// `<home>/.credentials.yaml` 强制 owner-only（组/他人可读即抛错），webserver
/// 处理器抛错后 res.destroy() 掐断连接，WebKit 侧表现为 credentials/set
/// "Load failed"（Mac 实机：旧版 dsh/迁移拷贝留下 644 的凭证文件）。
/// 组/他人位非零则归位为 600；文件缺失或已合规则空操作。
pub fn enforce_credentials_owner_mode() {
    enforce_owner_mode(&runtime::app_home().join(".credentials.yaml"));
}

/* ── webserver keep-alive 补丁 ─────────────────────────────────────────── */

/// 注入的 keep-alive 参数：65s 覆盖 WebKit 连接池的保留时长，消除「停顿后
/// 首个请求撞陈旧连接」的竞态窗口；headersTimeout 须 > keepAliveTimeout（Node 约束）。
const KEEPALIVE_PATCH: &str = "this.server.keepAliveTimeout = 65000;\n\t\t\tthis.server.headersTimeout = 66000;\n\t\t\t";
/// 注入锚点：已装包为未压缩 tsc 产物，该串在 dsh-host-webserver/lib/index.js 内唯一。
const KEEPALIVE_ANCHOR: &str = "this.server.listen(this.config.port";

/// webserver keep-alive 自愈补丁：dsh 用 Node 默认 keepAliveTimeout=5s，空闲连接
/// 5 秒即被服务端关闭；WebKit(macOS) 连接池保留更久且不自动重试 POST——用户停顿后
/// 首个请求（发消息/存凭证/加载预设）撞上陈旧连接即报
/// 「client api:... failed: Load failed」，重试才恢复（Mac 实机：多处偶发）。
/// 幂等（marker 检查）；锚点缺失（上游改版）时留证跳过，不影响启动。
pub fn patch_webserver_keepalive() {
    use std::io::Write;
    let Some(dsh_dir) = runtime::dsh_package_dir() else {
        return;
    };
    // npm 嵌套布局（实测）：dsh/node_modules/@deepseek-ai/dsh-host-webserver/...；
    // hoisted 布局兜底：node_modules/@deepseek-ai/dsh-host-webserver/...
    let nested = dsh_dir.join("node_modules/@deepseek-ai/dsh-host-webserver/lib/index.js");
    let hoisted = dsh_dir
        .parent()
        .map(|scope| scope.join("dsh-host-webserver/lib/index.js"));
    for candidate in [Some(nested), hoisted].into_iter().flatten() {
        let Ok(content) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        if content.contains("keepAliveTimeout = 65000") {
            return; // 已打补丁
        }
        if content.matches(KEEPALIVE_ANCHOR).count() != 1 {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(
                    log,
                    "[warn] keep-alive 补丁锚点不唯一/缺失（上游改版？），跳过: {}",
                    candidate.display()
                );
            }
            return;
        }
        let patched = content.replacen(
            KEEPALIVE_ANCHOR,
            &format!("{KEEPALIVE_PATCH}{KEEPALIVE_ANCHOR}"),
            1,
        );
        let tmp = candidate.with_extension(format!("js.patch-{}", std::process::id()));
        if std::fs::write(&tmp, patched).is_ok() && std::fs::rename(&tmp, &candidate).is_ok() {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[自愈] webserver keepAliveTimeout 5s -> 65s（{}）", candidate.display());
            }
            return;
        }
    }
    if let Some(mut log) = runtime::open_log_append() {
        let _ = writeln!(log, "[warn] 未找到 dsh-host-webserver，keep-alive 补丁跳过");
    }
}

/// 单文件补丁核心（纯函数便于单测）：返回注入后的内容；已打补丁/锚点异常返回 None。
fn patch_keepalive_contents(content: &str) -> Option<String> {
    if content.contains("keepAliveTimeout = 65000") {
        return None;
    }
    if content.matches(KEEPALIVE_ANCHOR).count() != 1 {
        return None;
    }
    Some(content.replacen(
        KEEPALIVE_ANCHOR,
        &format!("{KEEPALIVE_PATCH}{KEEPALIVE_ANCHOR}"),
        1,
    ))
}

/// 单文件归位（路径参数化便于单测）：返回 true 表示实际修改了权限。
#[cfg(unix)]
fn enforce_owner_mode(path: &std::path::Path) -> bool {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let mode = meta.permissions().mode();
    if mode & 0o077 == 0 {
        return false;
    }
    let mut perms = meta.permissions();
    perms.set_mode(0o600);
    let changed = std::fs::set_permissions(path, perms).is_ok();
    if changed {
        if let Some(mut log) = runtime::open_log_append() {
            let _ = writeln!(
                log,
                "[自愈] 凭证文件权限 {:o} -> 600（{}）",
                mode & 0o777,
                path.display()
            );
        }
    }
    changed
}

#[cfg(not(unix))]
fn enforce_owner_mode(_path: &std::path::Path) -> bool {
    false // Windows 无 POSIX 权限位，dsh 也跳过该检查（win32 直接 return）
}

/// 当前 DSH home：始终用 dsh-desktop 专属 home（与系统 dsh/persona 的 ~/.dsh 隔离）。
pub fn dsh_home() -> PathBuf {
    runtime::app_home()
}

fn core_version_marker() -> PathBuf {
    runtime::runtime_root().join("last-core-version")
}

/// spawn 前 profile 根配置写入探测（2026-11-05 真实故障：home/profiles/web/cordis.yml
/// 的写入被系统级拦截（EPERM errno -4048，精确到该单个文件，同目录其它文件正常，
/// 安全软件日志零记录——拦截者未定案），dsh compose 的 writeFileSync 被拒后服务
/// 无声挂死/崩退，UI 只有转圈，壳此前完全不可见）。
/// 以最小破坏方式探测该文件的可写性：
///  - 文件存在：以 WRITE 模式打开（不截断、不写内容），随即关闭；
///  - 文件不存在：create_dir_all 补目录后 create_new 建出 0 字节文件——dsh compose
///    每次启动都会整文件重写，留下的空文件无害。
/// 任一步 PermissionDenied → 返回带修复指引的错误，start_service_locked 在 spawn
/// 前直接失败（错误页可读），把「无声挂死」前置为「可读拦截」。
pub fn probe_profile_write() -> Result<(), String> {
    probe_profile_write_at(&dsh_home().join("profiles").join("web"))
}

fn probe_profile_write_at(dir: &Path) -> Result<(), String> {
    let path = dir.join("cordis.yml");
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Err(probe_blocked_message(&path, &format!("profile 目录无法创建（{e}）")));
    }
    let opened = if path.exists() {
        std::fs::OpenOptions::new().write(true).open(&path)
    } else {
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
    };
    match opened {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(probe_blocked_message(&path, &format!("写入被系统拦截（EPERM: {e}）")))
        }
        Err(e) => Err(format!(
            "profile 配置文件探测失败（{e}）。详情日志: {}",
            runtime::log_file().display()
        )),
    }
}

fn probe_blocked_message(path: &Path, why: &str) -> String {
    format!(
        "profile 配置文件 {} {why}。dsh 启动必须重写该文件，被拒会导致服务无声挂死。\n\
         处理建议：① 先尝试以管理员身份运行应用（应用内写文件被拒时，提权后写入正常——\
         2026-12-02 实机验证的是应用自带 Node 的写入；拒绝的来源未查明）；② 仍被拒时，\
         将 {} 下的整个 home 目录改名（如 home.broken-backup）后重启应用重建\
         （会话与凭证可从改名后的备份目录搬回）。\n\
         详情日志: {}",
        path.display(),
        runtime::runtime_root().display(),
        runtime::log_file().display()
    )
}


/// 核心 dsh 版本变化的结果：变化前后的版本，以及插件目录被清空、需要补装的 profile。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CoreChange {
    pub from: String,
    pub to: String,
    pub cleared: Vec<String>,
}

/// 核心 dsh 版本变化时清空各 profile 的 node_modules，强制按新核心重新解析插件。
/// 修复「核心升级但 profile 插件仍是旧版/符号链接指向残留安装」的版本错位（真实故障：
/// alpha.4 核心 + 旧 dsh-tool-subagent 缺 exports / 旧树 import .css 崩溃）。
/// 返回变化前后的版本与被清空的 profile 名单——清空后 bundle 实体全部失联，dsh 启动只解析不安装，
/// 调用方须对名单主动补装（install_profile_plugins），并先把钉在旧核心版本上的官方插件对齐到
/// 新核心（align_official_plugins）。版本没变、或首次运行只记录时 cleared 为空。
pub fn refresh_profile_plugins_if_core_changed() -> CoreChange {
    let Some(cur) = installed_dsh_version() else { return CoreChange::default() };
    let marker = core_version_marker();
    let prev = std::fs::read_to_string(&marker).unwrap_or_default();
    let prev = prev.trim().to_string();
    if prev.is_empty() {
        let _ = std::fs::write(&marker, &cur);
        return CoreChange::default(); // 首次运行：仅记录，避免误清健康环境
    }
    if prev == cur {
        return CoreChange::default();
    }
    let _ = std::fs::write(&marker, &cur);
    let profiles = dsh_home().join("profiles");
    let Ok(entries) = std::fs::read_dir(&profiles) else {
        return CoreChange { from: prev, to: cur, cleared: Vec::new() };
    };
    let mut cleared = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let nm = e.path().join("node_modules");
        if nm.is_dir() && std::fs::remove_dir_all(&nm).is_ok() {
            cleared.push(name);
        }
    }
    if !cleared.is_empty() {
        if let Some(mut log) = runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(
                log,
                "[自愈] 核心 {prev} -> {cur}，清空 {} 个 profile 插件目录强制重装: {}",
                cleared.len(),
                cleared.join(",")
            );
        }
    }
    CoreChange { from: prev, to: cur, cleared }
}

/// home/profiles 下含 package.json 的 profile 名单（插件补装的目标集合）。
pub fn profile_names() -> Vec<String> {
    let profiles = dsh_home().join("profiles");
    let Ok(entries) = std::fs::read_dir(&profiles) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().is_dir() && e.path().join("package.json").is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect()
}

/// 构造调用便携 dsh CLI 的 Command（环境与 supervisor::spawn_dsh 的 Portable 分支对齐：
/// DSH_HOME 指向专属 home、缓存收进自有目录、PATH 前置自带 node、cwd 在 node 目录；
/// 非 Windows 补 HOME/NODE_PATH 保 ESM 解析）。运行时未就绪返回 None。
pub(crate) fn dsh_cli_command() -> Option<Command> {
    let node = runtime::node_exe();
    let bin = runtime::dsh_bin_js();
    if !node.exists() || !bin.exists() {
        return None;
    }
    let node_dir = node.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    let sys = std::env::var("PATH").unwrap_or_default();
    let mut c = Command::new(&node);
    c.arg(&bin);
    c.env("PATH", format!("{}{}{}", node_dir.display(), sep, sys));
    let home = dsh_home();
    c.env("DSH_HOME", &home);
    c.env("npm_config_cache", home.join(".npm-cache"));
    c.current_dir(&node_dir);
    #[cfg(not(windows))]
    {
        let home_env = std::env::var("HOME").unwrap_or_default();
        let nm = runtime::runtime_root().join("node").join("lib").join("node_modules");
        let dsh_nm = nm.join("@deepseek-ai").join("dsh").join("node_modules");
        c.env("HOME", home_env)
            .env("NODE_PATH", format!("{}:{}", nm.display(), dsh_nm.display()));
    }
    runtime::configure_command(&mut c).ok()?;
    Some(c)
}

/// 逐个执行 `dsh plugin --profile <name> install`：把「profile 配置在场而插件实体
/// 失联」（核心更新清空了插件目录、profile 配置外部带入、上次安装被打断等）的
/// bundle 按当前清单重新装回 profile 目录。输出 tee 进日志；单个 profile 失败
/// 不影响其余，全部结束后汇总报错。
pub fn install_profile_plugins(profiles: &[String], why: &str) -> Result<(), String> {
    if profiles.is_empty() {
        return Ok(());
    }
    // `dsh plugin install` 内部拉 pnpm——无系统 Node/pnpm 的机器（2026-09-16 新机）
    // 必须先把 pnpm 备进便携 runtime（dsh_cli_command 已把该目录前置进子进程 PATH）。
    if let Err(e) = ensure_pnpm_available() {
        return Err(format!("pnpm 不可用，无法补装 profile 插件: {e}"));
    }
    let mut log = runtime::open_log_append();
    let mut failures: Vec<String> = Vec::new();
    for name in profiles {
        let Some(mut c) = dsh_cli_command() else {
            return Err("便携运行时未就绪，无法补装 profile 插件".into());
        };
        c.args(["plugin", "--profile", name, "install"]);
        if let Some(f) = log.as_mut() {
            use std::io::Write;
            let _ = writeln!(f, "[自愈] {why}：补装 profile 插件（{name}）…");
        }
        let result = no_window(&mut c).output();
        match result {
            Ok(o) => {
                tee_bytes(&mut log, &o.stdout);
                tee_bytes(&mut log, &o.stderr);
                if !o.status.success() {
                    let stderr = String::from_utf8_lossy(&o.stderr);
                    failures.push(format!(
                        "{name}: {}",
                        npm_failure_text(&stderr)
                    ));
                }
            }
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} 个 profile 插件补装失败: {}",
            failures.len(),
            failures.join("；")
        ))
    }
}

/// profile 的 package.json 里精确钉在 `version` 上的官方插件依赖（`@deepseek-ai/dsh-*`）：
/// (包名, 版本)，按包名排序。范围写法（`^`、`>=`）、路径写法（`file:`）与别的发布者的包都不算。
fn official_deps_pinned_to(package_json: &str, version: &str) -> Vec<(String, String)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(package_json) else {
        return Vec::new();
    };
    let Some(deps) = value.get("dependencies").and_then(|d| d.as_object()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = deps
        .iter()
        .filter_map(|(name, spec)| Some((name.clone(), spec.as_str()?.to_owned())))
        .filter(|(name, spec)| name.starts_with("@deepseek-ai/dsh-") && spec == version)
        .collect();
    out.sort();
    out
}

/// 一条官方命令的结果：是否成功；失败时的输出（写文案用）。
type OfficialOutcome = (bool, String);

/// 核心版本变化后，把各 profile 里精确钉在**旧核心版本**上的官方插件（`@deepseek-ai/dsh-*`）
/// 用官方命令换到与新核心同版本：`dsh plugin --profile <p> add <包>@<新核心版本>`。
///
/// 为什么（2026-12-06 真机，0.2.3-alpha.3 → alpha.4）：经插件管理页装的官方插件是精确钉版的，
/// 新核心的兼容性检查会拒绝旧版本（`installation rejected: Plugin … is incompatible with
/// dsh …`），启动时 `skipping profile bundle`——飞书渠道整个不加载，而壳只在日志里留了一行。
/// 官方插件与核心同线发布（同一天都有 `@<新核心版本>` 的发布件），对齐到同版本就是上游预期的
/// 组合。没有同版本发布件时官方命令会失败：保持原样并如实报告，不替用户做「接受风险」的豁免
/// （那是 `dsh plugin allow-version --accept-risk`，得本人决定）。非官方插件（@dsh-extra/*、
/// dsh-yuyi 等）用的是版本范围，不动。
///
/// 返回（已对齐的「profile：包@版本」，没对齐的「profile：包 仍是 旧版本（原因）」）。
pub fn align_official_plugins(profiles: &[String], change: &CoreChange) -> (Vec<String>, Vec<String>) {
    let pinned = pinned_official_plugins(profiles, &change.from);
    if pinned.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // `dsh plugin add` 内部拉 pnpm——先把 pnpm 备进便携运行时（同 install_profile_plugins）
    if let Err(e) = ensure_pnpm_available() {
        return (Vec::new(), vec![format!("pnpm 不可用，无法对齐官方插件：{e}")]);
    }
    let mut log = runtime::open_log_append();
    align_pinned_with(&pinned, &change.to, &mut |profile, spec| {
        let Some(mut c) = dsh_cli_command() else {
            return (false, "便携运行时未就绪".to_string());
        };
        c.args(["plugin", "--profile", profile, "add", spec]);
        match no_window(&mut c).output() {
            Ok(o) => {
                tee_bytes(&mut log, &o.stdout);
                tee_bytes(&mut log, &o.stderr);
                (o.status.success(), String::from_utf8_lossy(&o.stderr).into_owned())
            }
            Err(e) => (false, e.to_string()),
        }
    })
}

/// 各 profile 里钉在 `version` 上的官方插件：(profile，[(包，旧版本)])，profile 按传入顺序。
fn pinned_official_plugins(profiles: &[String], version: &str) -> Vec<(String, Vec<(String, String)>)> {
    if version.is_empty() {
        return Vec::new();
    }
    profiles
        .iter()
        .filter_map(|name| {
            let text = std::fs::read_to_string(dsh_home().join("profiles").join(name).join("package.json")).ok()?;
            let pins = official_deps_pinned_to(&text, version);
            (!pins.is_empty()).then(|| (name.clone(), pins))
        })
        .collect()
}

/// 对齐的主体，命令的执行方式由调用方给（真实环境是 dsh CLI；测试换成假件）。每条命令之后
/// 回读 package.json，以依赖声明为准：声明已是新版本才算对齐（退出码非零只留日志）；
/// 官方命令「成功结束」但声明没变的，不算对齐。
fn align_pinned_with(
    pinned: &[(String, Vec<(String, String)>)],
    to: &str,
    run: &mut dyn FnMut(&str, &str) -> OfficialOutcome,
) -> (Vec<String>, Vec<String>) {
    let mut aligned = Vec::new();
    let mut failed = Vec::new();
    let mut log = runtime::open_log_append();
    // 最多两遍。官方命令装完后做兼容性检查：这次命令新装进来的不兼容插件会让整条命令被拒并
    // 回滚（2026-12-12 用 0.3.0-alpha.1 实测：插件目录刚被清空时，第一条 add 把其余旧版插件
    // 一并装回，被拒后 package.json 原样恢复），而已经在 node_modules 里的旧版插件只告警。
    // 所以第一遍没对齐的在第二遍再试一次——那时其余的都已换到新版本。
    let mut pending: Vec<(String, String, String)> = pinned
        .iter()
        .flat_map(|(profile, pins)| pins.iter().map(move |(pkg, old)| (profile.clone(), pkg.clone(), old.clone())))
        .collect();
    for pass in 0..2 {
        let mut retry = Vec::new();
        for (profile, pkg, old) in pending {
            let spec = format!("{pkg}@{to}");
            let again = if pass == 0 { "" } else { "（重试）" };
            if let Some(f) = log.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "[自愈] 官方插件随核心对齐（{profile}）：{pkg} {old} → {to}{again}…");
            }
            let (ok, output) = run(&profile, &spec);
            // 以结果为准：依赖声明已经是新版本才算对齐
            let declared = std::fs::read_to_string(dsh_home().join("profiles").join(&profile).join("package.json"))
                .ok()
                .is_some_and(|text| official_deps_pinned_to(&text, to).iter().any(|(p, _)| p == &pkg));
            if declared {
                if !ok {
                    if let Some(f) = log.as_mut() {
                        use std::io::Write;
                        let _ = writeln!(
                            f,
                            "[warn] 官方插件已对齐，但官方命令退出码非零（{profile}：{spec}）：{}",
                            npm_failure_text(&output)
                        );
                    }
                }
                aligned.push(format!("{profile}：{spec}"));
                continue;
            }
            let why = if ok { "官方命令结束了，但依赖声明没有变".to_string() } else { npm_failure_text(&output) };
            retry.push((profile, pkg, old, why));
        }
        if retry.is_empty() {
            return (aligned, failed);
        }
        failed = retry.iter().map(|(profile, pkg, old, why)| format!("{profile}：{pkg} 仍是 {old}（{why}）")).collect();
        pending = retry.into_iter().map(|(profile, pkg, old, _)| (profile, pkg, old)).collect();
    }
    (aligned, failed)
}

/// 对齐结果的用户文案（通知用）：说清核心从哪到哪、哪些官方插件跟上了、哪些没有以及后果。
pub fn align_notice(change: &CoreChange, aligned: &[String], failed: &[String]) -> String {
    let mut parts = Vec::new();
    if !aligned.is_empty() {
        parts.push(format!(
            "DSH 核心 {} → {}：已把 {} 个官方插件更新到与新核心同版本（官方插件随核心精确钉版，\
             旧版本会被新核心的兼容性检查跳过）：{}",
            change.from,
            change.to,
            aligned.len(),
            aligned.join("；")
        ));
    }
    if !failed.is_empty() {
        parts.push(format!(
            "{} 个官方插件没有对齐，保持原版本，新核心会跳过它们（可在插件管理页更新）：{}",
            failed.len(),
            failed.join("；")
        ));
    }
    parts.join("\n")
}

/// 安装便携运行时（幂等）：Node 缺则下载解压，dsh 缺则 npm -g 安装固定版本。
/// 每步经 status 更新到加载页。供首启引导与托盘升级共用。
/// 与 supervisor 流程共用同一把 FlowGate 闸锁：在途流程未结束时排队等待而非静默
/// 放弃——用户在服务启动中途点「安装运行环境」，安装请求不再凭空消失。
pub fn install_runtime(app: &tauri::AppHandle) -> Result<(), String> {
    let state: tauri::State<crate::AppState> = app.state();
    state.restarting.acquire();
    let result = install_runtime_inner(app);
    state.restarting.release();
    result
}

fn install_runtime_inner(app: &tauri::AppHandle) -> Result<(), String> {
    let root = runtime::runtime_root();
    let node_dir = root.join("node");
    std::fs::create_dir_all(&root).map_err(|e| format!("无法创建数据目录: {e}"))?;

    // 1) 便携 Node：缺失则下载解压（按平台选发行版，顶层目录改名为 node）
    if !runtime::node_exe().is_file() || runtime::portable_npm_cli_js().is_none() {
        let archive = node_archive_name()?;
        status::set(app, &format!("正在下载 Node v{NODE_VERSION}（镜像加速）…"));
        let downloads = root.join("downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| format!("{e}"))?;
        let zip = downloads.join(&archive);
        let mut last_err = String::new();
        let mut ok = false;
        for url in node_mirror_urls() {
            match download(&url, &zip) {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) => last_err = e,
            }
        }
        if !ok {
            return Err(format!("Node 下载失败：{last_err}"));
        }
        status::set(app, "正在解压 Node…");
        let extract_to = root.join("node-extract");
        let _ = std::fs::remove_dir_all(&extract_to);
        std::fs::create_dir_all(&extract_to).map_err(|e| format!("{e}"))?;
        // bsdtar（win/mac）与 gnu tar 均可直接解 zip/tar.gz/tar.xz
        let tar = if cfg!(windows) { "tar.exe" } else { "tar" };
        let mut c = Command::new(tar);
        c.args(["-xf"]).arg(&zip).arg("-C").arg(&extract_to);
        no_window(&mut c)
            .status()
            .map_err(|e| format!("解压失败: {e}"))
            .and_then(|s| if s.success() { Ok(()) } else { Err("解压失败".into()) })?;
        let inner = extract_to.join(node_inner_dir()?);
        // 旧目录清不掉 = 有文件被进程占用（2026-11-17 实机：13 个 guardian 重启
        // 循环漏杀的孤儿 dsh node 进程锁死 node_modules，remove_dir_all 半途
        // 而废 → rename 报 ERROR_DIR_NOT_EMPTY「目录不是空的」，用户无从知道
        // 真因）。失败不再静默：带出原始错误与可操作指引。
        // ⚠ 目录本来就不存在（全新首装，CI 冒烟 scratch LOCALAPPDATA 实证
        // v0.1.82 连红）是正常路径，必须放行——只拦「存在但删不掉」。
        stash_cua_native(); // node 目录即将整树重建，先缓存自建 cua 原生 exe
        // 同一个道理：旧运行时里的官方电脑操作 helper 若还在跑，它的 exe 占着目录，删到一半就废
        stop_runtime_helpers(&node_dir, "重装便携 Node 之前")?;
        if node_dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&node_dir) {
                return Err(format!(
                    "安装 Node 失败：旧运行时目录清理失败（{e}）——通常是有 node 进程仍占用其下文件（如未随应用退出的 dsh 服务残留）。请重启应用（启动时自动清扫本应用孤儿进程）或手动结束相关 node.exe 后重试"
                ));
            }
        }
        std::fs::rename(&inner, &node_dir).map_err(|e| format!("安装 Node 失败: {e}"))?;
        let _ = std::fs::remove_dir_all(&extract_to);
        let _ = std::fs::remove_file(&zip);
    }

    // 2) dsh 固定基线版本：便携 npm -g 装入 node 目录（升级走 upgrade_dsh 的远程清单）
    if !runtime::dsh_bin_js().exists() {
        status::set(app, &format!("正在安装 DSH v{DSH_VERSION}（首次约 1~3 分钟）…"));
        npm_install_dsh(DSH_VERSION)?;
    }
    // 3) 镜像完整性校验：npmmirror 可能滞后返回缺 --no-open 的旧 tarball（真实故障）。
    // 装完探测能力，不完整则切官方源强制重装，保证启动参数与包能力一致。
    if !web_supports_no_open() {
        status::set(app, "镜像包不完整，切换官方源重装 DSH…");
        if let Some(mut log) = runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[自愈] 镜像 tarball 缺 --no-open，切 npmjs 重装 v{DSH_VERSION}");
        }
        npm_install_dsh_once(DSH_VERSION, "--registry=https://registry.npmjs.org")?;
    }
    if runtime::ready_root().is_none() {
        return Err("安装后自带 Node/npm/DSH 仍不完整，请查看运行时安装日志".into());
    }
    // 运行时完整性清单（对照官方 desktop-runtime.json）：记下关键文件的 size+sha256，
    // 之后启动时校验「安装有没有被截断/文件有没有被替换损坏」。写失败不阻断安装。
    match crate::runtime_manifest::write(&runtime::runtime_root(), DSH_VERSION) {
        Ok(n) => {
            if let Some(mut log) = runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[清单] 运行时完整性清单已写入 {n} 项（dsh v{DSH_VERSION}）");
            }
        }
        Err(e) => {
            if let Some(mut log) = runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[warn] 运行时清单写入失败（不阻断安装）: {e}");
            }
        }
    }
    // 自愈 / 首装 / 托盘安装这条路径在服务启动前跑电脑操作自检（已切换的机器升级壳后把托管块
    // 对齐到当前写法 / 重指向 helper；用户在插件页改过的开关原样保留，有改动才通知）；
    // 运行时完好的常规启动在 supervisor::resolve_launch 里调同一个函数
    crate::cua_provider::refresh_and_notify(app);
    Ok(())
}

/// Windows Computer Use 原生后端（自建 exe）跨 npm 重装保留：
/// 上游 npm 包声明 native/bin 但发布流水线从未跑 dotnet 构建（alpha.1→alpha.3 逐包
/// 实证，38 文件无 exe），本机 dotnet publish 自建的 dsh-cua-windows.exe 手工放回
/// 包目录后 Computer Use 才能起后端。npm install 每次整树换血都会把它抹掉（真实
/// 痛点：2026-11-22 手工归位过一次，重装运行时又得重拷）——npm 装前 stash 进
/// runtime cache、装后原位回填。alpha.3 上游 JS 客户端已补 hello 握手 + runtimeKey
/// 回验（cua-windows lib/index.js:564/584，2026-11-22 记录的客户端协议缺陷已修复），
/// exe 回填后 Computer Use 有望首次端到端可用。cache 放 runtime_root()/cache/cua-native/
/// （node 目录整树删除也动不到）。
///
/// 0.2.3-alpha.4 起 npm 包自带官方 helper：那是 npm 自己带来的完整一目录（exe + 依赖 DLL），
/// 重装会原样再来一份，没有可保留的自建件——包里带逐文件哈希的 `cua-helper.json` 时不再
/// stash。回填只在包里没有 exe 时才做（见 restore_cua_native），不会覆盖 npm 带来的那份。
fn cua_native_pkg_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dsh_dir) = runtime::dsh_package_dir() {
        // npm 嵌套布局：dsh 包自带 node_modules（用户 alpha.2 树实证形态）
        out.push(dsh_dir.join("node_modules").join("@deepseek-ai").join("dsh-cua-windows"));
        // npm 平铺布局：@deepseek-ai scope 直下（alpha.3 全树安装实证形态）
        if let Some(scope) = dsh_dir.parent() {
            out.push(scope.join("dsh-cua-windows"));
        }
    }
    out
}

fn stash_cua_native() {
    if !cfg!(windows) {
        return;
    }
    use std::io::Write;
    let cache = runtime::runtime_root()
        .join("cache")
        .join("cua-native")
        .join("dsh-cua-windows.exe");
    for pkg in cua_native_pkg_dirs() {
        let dir = pkg.join("native").join("bin").join("win-x64");
        let exe = dir.join("dsh-cua-windows.exe");
        if !exe.is_file() {
            continue;
        }
        // npm 包自带的那份（旁边有逐文件哈希清单）：重装原样再来，不是需要保留的自建件
        if dir.join("cua-helper.json").is_file() {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[cua] npm 包自带官方 helper，无需缓存：{}", exe.display());
            }
            return;
        }
        if let Some(dir) = cache.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[warn] cua 原生 exe 缓存目录创建失败（升级后需手工重拷）: {e}");
                }
                return;
            }
        }
        match std::fs::copy(&exe, &cache) {
            Ok(_) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[cua] 自建原生 exe 已缓存，npm 重装后自动回填: {}", exe.display());
                }
            }
            Err(e) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[warn] cua 原生 exe 缓存失败（升级后需手工重拷）: {e}");
                }
            }
        }
        return;
    }
}

fn restore_cua_native() {
    if !cfg!(windows) {
        return;
    }
    use std::io::Write;
    let cache = runtime::runtime_root()
        .join("cache")
        .join("cua-native")
        .join("dsh-cua-windows.exe");
    if !cache.is_file() {
        return;
    }
    for pkg in cua_native_pkg_dirs() {
        // 只回填真实包目录（npm 装好的 JS 客户端在哪儿，exe 就跟到哪儿）；
        // 包不在树里说明上游改了依赖结构，不凭空造目录
        if !pkg.join("package.json").is_file() {
            continue;
        }
        let exe = pkg.join("native").join("bin").join("win-x64").join("dsh-cua-windows.exe");
        if exe.is_file() {
            return; // 上游已带（等 rc 修复）或已在位，不动
        }
        let Some(dir) = exe.parent() else { return };
        match std::fs::create_dir_all(dir).and_then(|_| std::fs::copy(&cache, &exe)) {
            Ok(_) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[cua] 自建原生 exe 已回填 {}（跨升级保留）", exe.display());
                }
            }
            Err(e) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[warn] cua 原生 exe 回填失败（Computer Use 将不可用，可手工重拷）: {e}");
                }
            }
        }
        return;
    }
}

pub fn disable_third_party_plugins(_app: &tauri::AppHandle) -> Result<String, String> {
    let profiles = runtime::app_home().join("profiles");
    let entries = std::fs::read_dir(&profiles).map_err(|e| format!("读 profiles 目录失败: {e}"))?;
    let mut touched: Vec<(String, Option<String>)> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.join("package.json").is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let backup = sanitize_profile(&dir)?;
        touched.push((name, backup));
    }
    if let Some(mut log) = runtime::open_log_append() {
        use std::io::Write;
        let _ = writeln!(
            log,
            "[救援] 禁用第三方插件（bundles 重置为官方纯净集，patch 改名备份）: {}",
            touched
                .iter()
                .map(|(n, b)| format!("{n}{}", b.as_deref().map(|p| format!("→{p}")).unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    if touched.is_empty() {
        return Ok("未发现 profile，直接重启".into());
    }
    let restorable: Vec<&str> = touched.iter().filter_map(|(_, b)| b.as_deref()).collect();
    Ok(if restorable.is_empty() {
        format!("已把 {} 个 profile 的插件集重置为官方纯净列表（原本无 patch 文件）", touched.len())
    } else {
        format!(
            "已把 {} 个 profile 的插件集重置为官方纯净列表（原 patch 备份为 {}，恢复 = 改名回 cordis.patch.yml）",
            touched.len(),
            restorable.join("、")
        )
    })
}

/// 对单个 profile 执行上游 `sanitizeProfile`（调用方须已停服务）。
/// 用便携 node 跑一段内联 ESM：dsh-app-boot 在运行时安装树里，ESM 导入不走
/// NODE_PATH，所以按绝对路径转 file URL 再动态 import。
/// 官方纯净 web profile 的 bundle 集（dsh-official-bundles 的 PROFILE_TEMPLATES.web）。
/// 提为常量便于单测断言「救援后只剩这两个」。
pub(crate) const PURE_WEB_BUNDLES: [&str; 2] = ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app"];

/// 构造救援脚本（纯函数便于单测）：动态 import 上游 dsh-app-boot，调 sanitizeProfile，
/// 结果（含异常）统一以末行 JSON 吐到 stdout。
fn sanitize_script(boot_index: &str, profile_dir: &str) -> String {
    let bundles = PURE_WEB_BUNDLES
        .iter()
        .map(|b| format!("{b:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "const {{ pathToFileURL }} = await import('node:url');\n\
         try {{\n\
           const boot = await import(pathToFileURL({boot_index:?}).href);\n\
           const backup = boot.sanitizeProfile('dsh', {profile_dir:?}, [{bundles}]);\n\
           console.log(JSON.stringify({{ ok: true, backup: backup ?? null }}));\n\
         }} catch (e) {{\n\
           console.log(JSON.stringify({{ ok: false, error: String((e && e.message) || e) }}));\n\
         }}"
    )
}

/// 解析救援脚本的末行 JSON（纯函数便于单测）：Ok(Some(backup)) / Ok(None) / Err。
fn parse_sanitize_result(stdout: &str, stderr: &str) -> Result<Option<String>, String> {
    let last = stdout.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("");
    let parsed: serde_json::Value = serde_json::from_str(last.trim()).map_err(|e| {
        let stderr_head: Vec<&str> = stderr.lines().take(3).collect();
        format!("救援脚本输出无法解析（{e}）：{}", stderr_head.join(" | "))
    })?;
    if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(format!(
            "上游 sanitizeProfile 失败: {}",
            parsed.get("error").and_then(|v| v.as_str()).unwrap_or("未知错误")
        ));
    }
    Ok(parsed.get("backup").and_then(|v| v.as_str()).map(str::to_string))
}

fn sanitize_profile(profile_dir: &std::path::Path) -> Result<Option<String>, String> {
    let node = runtime::node_exe();
    if !node.is_file() {
        return Err("应用自带 Node 未就绪，无法执行插件救援".into());
    }
    let boot_index = runtime::runtime_root()
        .join("node")
        .join(if cfg!(windows) { "node_modules" } else { "lib/node_modules" })
        .join("@deepseek-ai")
        .join("dsh")
        .join("node_modules")
        .join("@deepseek-ai")
        .join("dsh-app-boot")
        .join("lib")
        .join("index.js");
    if !boot_index.is_file() {
        return Err(format!("找不到 dsh-app-boot（{}），无法执行插件救援", boot_index.display()));
    }
    let profile = profile_dir.display().to_string();
    let boot = boot_index.display().to_string();
    let script = sanitize_script(&boot, &profile);
    let mut cmd = std::process::Command::new(&node);
    cmd.arg("--input-type=module").arg("-e").arg(script);
    runtime::configure_command(&mut cmd)?;
    runtime::no_window(&mut cmd);
    let out = cmd.output().map_err(|e| format!("启动救援脚本失败: {e}"))?;
    parse_sanitize_result(
        &String::from_utf8_lossy(&out.stdout),
        &String::from_utf8_lossy(&out.stderr),
    )
}

/// 升级检查与安装（不含服务重启）：只升级应用自有运行时；缺失时先装基线。
/// 返回给用户的状态文案。
pub fn upgrade_dsh(app: &tauri::AppHandle) -> Result<String, String> {
    if npm_tool().is_none() {
        // 自有运行时缺失：先装基线，不使用系统安装。
        install_runtime(app)?;
    }
    let target = target_version()?;
    upgrade_log(&format!(
        "目标版本 v{target}（当前 {}）",
        installed_dsh_version().unwrap_or_else(|| "无".into())
    ));
    // 升级护栏：npm latest 超出壳已适配的版本线时拒绝，防止“升级按钮变砖”。
    // DSH_DESKTOP_DSH_VERSION 显式指定视为知情强制，绕过护栏（逃生门）。
    if std::env::var("DSH_DESKTOP_DSH_VERSION").map_or(true, |v| v.is_empty()) {
        if let Some(t) = version_triple(&target) {
            if t > DSH_MAX_ADAPTED {
                return Err(format!(
                    "DSH v{target} 超出当前应用已适配的运行时版本（≤0.{}.{}.x）：跨版本线可能存在认证/事件流/插件代际变化。请先把 dsh-desktop 应用本体升级到配套版本；如确需强制，可设环境变量 DSH_DESKTOP_DSH_VERSION 指定目标版本。",
                    DSH_MAX_ADAPTED.0, DSH_MAX_ADAPTED.1
                ));
            }
        }
    }
    let installed = installed_dsh_version();
    if installed.as_deref() == Some(target.as_str()) {
        let pinned = std::env::var("DSH_DESKTOP_DSH_VERSION")
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        return Ok(if pinned {
            format!("DSH 运行时已是最新 v{target}（钉版 DSH_DESKTOP_DSH_VERSION 生效中，删除该环境变量可恢复自动跟随最新）")
        } else {
            format!("DSH 运行时已是最新 v{target}")
        });
    }
    status::set(app, &format!("正在安装 DSH 运行时 v{target}…"));
    npm_install_dsh(&target)?;
    // 电脑操作已托管的 profile 随运行时对齐（尽力而为，不阻断）：官方 Cua Driver 提供方的插件版本
    // 跟到新版本；官方 Windows 后端——新运行时的包自带 helper（0.2.3-alpha.4 起）时托管块去掉
    // helperPath 改用它，包不带时按新版本重建 helper 并把 helperPath 重指向过去
    let from = installed.unwrap_or_else(|| "无".into());
    Ok(format!("DSH 运行时已升级到 v{target}（原 {from}）"))
}

/// 托盘「升级 DSH 运行时」：停服务 → 检查并安装 → 重新启动。
/// 模式盲项收编：远程模式下不「停服务」（本地 child 恒为 None）、不撤 origin，
/// 升级完成后按远程模式重连——绝不 start_service 把本地服务拉起来顶掉远程页面
/// （升级的本地运行时等下次回到本地时生效）。
/// 升级链路统一日志前缀（guardian classify_line 规则依赖 `[upgrade] 失败` 前缀，
/// 勿改名）。升级此前只在安装段落日志——取消/查询失败等终态全靠一闪而过的状态
/// 文字，2026-11-30 排查实机故障时日志里 11-05 后零痕迹，无从定位。
fn upgrade_log(msg: &str) {
    if let Some(mut log) = runtime::open_log_append() {
        use std::io::Write;
        let _ = writeln!(log, "[upgrade] {msg}");
    }
}

pub fn upgrade_runtime(app: &tauri::AppHandle) {
    upgrade_log("开始（托盘入口）");
    // 任务感知退出（对照官方 update-tasks inspect）：升级要停服务/杀树，先问。
    // 本函数已由托盘 spawn 在线程内执行，阻塞确认框安全。
    if !supervisor::confirm_before_interrupt(
        app,
        "dsh 可能正在执行任务，或会话尚未结束。\n升级会停止服务并中断这些任务，仍要继续吗？",
    ) {
        upgrade_log("已取消：任务确认未放行（用户取消或确认框占线）");
        status::set(app, "已取消升级：等待当前任务结束后再试");
        return;
    }
    status::set(app, "正在查询 npm 上 DSH 运行时的最新版本…");
    let state: tauri::State<crate::AppState> = app.state();
    let remote_mode = *state.mode.lock().unwrap() == "remote";
    if !remote_mode {
        // 先停服务，避免替换运行中的文件
        if let Some(mut child) = state.child.lock().unwrap().take() {
            supervisor::kill_tree(child.id() as u32);
            let _ = child.wait();
        }
        *state.origin.lock().unwrap() = None;
    }
    // 回加载页显示升级进度（远程模式仅导航不撤 origin：升级失败仍可直接重连）
    crate::webview::navigate_to_loader(app);
    match upgrade_dsh(app) {
        Ok(msg) => {
            upgrade_log(&format!("完成：{msg}"));
            let next = if remote_mode { "正在重连远程实例…" } else { "正在启动服务…" };
            status::set(app, &format!("{msg}，{next}"));
        }
        Err(e) => {
            upgrade_log(&format!("失败：{e}"));
            status::fail(app, &e);
            return;
        }
    }
    if remote_mode {
        if let Err(e) = supervisor::connect_remote_flow(app) {
            status::fail(app, &e);
        }
    } else if let Err(e) = supervisor::start_service(app) {
        status::fail(app, &e);
    }
}

/// 首启安装入口：安装完成后自动续跑启动序列。
/// 模式盲项收编：「安装运行环境」按钮理论上只在本地错误态出现，仍按模式防御性分派——
/// 远程模式下安装完成后重连远程实例，不拉本地服务。
pub fn install_and_start(app: &tauri::AppHandle) {
    if let Err(e) = install_runtime(app) {
        status::fail(app, &e);
        return;
    }
    let remote_mode = {
        let state: tauri::State<crate::AppState> = app.state();
        // 先落局部变量再比较：块尾表达式会让 MutexGuard 临时值活过 state 的析构（E0597）
        let mode = *state.mode.lock().unwrap();
        mode == "remote"
    };
    if remote_mode {
        status::set(app, "运行环境就绪，正在重连远程实例…");
        if let Err(e) = supervisor::connect_remote_flow(app) {
            status::fail(app, &e);
        }
        return;
    }
    status::set(app, "运行环境就绪，正在启动服务…");
    if let Err(e) = supervisor::start_service(app) {
        status::fail(app, &e);
    }
}

/* ── 数字分身套件一键安装（D2b） ── */

/** 托盘「安装数字分身套件」流程：

    1) 读 `suite_path::read()` 拿持久化的套件根；失效（文件无 / 目录删了）则
       调 `suite_path::pick(app)` 弹原生文件夹选择器让用户选；选完 `write()` 落盘
    2) 校验目录下存在 `install-all.bat`——缺失立即报错并弹系统通知
    2.5) 装前快照 profile 清单与锁文件（`suite-install-backup/`）——脚本失败或
       探针失败时回滚用，防止半成品 manifest 让下次启动变 boot 毒药
       （2026-09-10 dsh-memory 解析断裂事故的教训）
    3) `cmd /c install-all.bat` 同步跑，捕获 stdout/stderr 全量写日志
    3.5) 探针校验：逐个 link: 依赖用宿主 Node import 其主机侧入口——复现 dsh
       启动的加载路径，把「装完才发现解析断裂」拦在重启之前；失败则回滚 +
       报错 + 不重启
    4) 成功 → 写 `installed-suite.json` 标记 + 系统通知 + `supervisor::restart_by_mode`
       让 dsh 重新加载 11 个插件 + 物化 digital-twin preset
    5) 失败 → 回滚 manifest + `status::fail` + 系统通知 + stderr 尾部透传（≤8 行）

    与 `install_runtime` / `upgrade_runtime` 共用同一把 FlowGate 闸锁——在途流程未
    结束时点会排队而非静默放弃。

    不抽去新文件 / 不开新 module——install.rs 已经是"安装子进程并与 dsh 交互"的
    收敛点，加新函数自然符合既有阅读路径。

    远程模式由 `tray::entry_visible` 在菜单层隐藏（远程实例装不到本地 dsh）。
*/
/// 套件安装通道（2026-09-10 需求方确认的双通道设计）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SuiteChannel {
    /// 本地调试：link: 链接本地 meta-repo 根，改源码重启即生效——面向套件开发者。
    /// 需要本机有仓库 + 子模块 checkout + 插件已构建（lib/ 存在）。
    Local,
    /// 生产：从各插件仓库的 GitHub Release 拉构建物 tarball——面向最终用户，
    /// 目标机无需仓库与工具链；重跑一次 = 升级到最新 Release（安装器按 tag 刷新 URL）。
    Release,
}

impl SuiteChannel {
    /// 状态栏/通知里的人话标签。
    fn label(self) -> &'static str {
        match self {
            SuiteChannel::Local => "本地调试",
            SuiteChannel::Release => "生产（GitHub Release）",
        }
    }

    /// 安装器仓库与分支（生产通道运行时拉取官方安装器——单一实现、零漂移：
    /// 壳不内置副本，套件仓库更新安装器后所有机器即刻受益）。
    /// 附 `?cb=<时间戳>`：raw 走 CDN 缓存（实测推送后需数分钟才全网刷新），
    /// 带唯一查询串强制回源，避免「刚修好的安装器拉到的还是旧副本」。
    fn installer_urls(self) -> Vec<String> {
        let cb = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        match self {
            SuiteChannel::Local => Vec::new(),
            SuiteChannel::Release => vec![
                format!("https://raw.githubusercontent.com/lomehong/digital-twin/main/install-all.bat?cb={cb}"),
                // ghfast 镜像兜底：与更新器 endpoints 同款国内可达性策略
                format!("https://ghfast.top/https://raw.githubusercontent.com/lomehong/digital-twin/main/install-all.bat?cb={cb}"),
            ],
        }
    }
}

/** 托盘「安装数字分身套件」流程（双通道共用主体，仅"安装器从哪来 + 传什么参数"不同）：

    1) 定位安装器：
       - 本地调试：读 `suite_path::read()` 拿持久化的套件根；失效则弹文件夹选择器，选完落盘；
         校验目录下存在 `install-all.bat`。
       - 生产：从官方仓库 raw 拉最新 `install-all.bat`（含 ghfast 镜像兜底）落到
         `runtime_root/suite-installer/`，不经用户选目录——目标机无需任何本地仓库。
    2.5) 装前快照 profile 清单与锁文件（`suite-install-backup/`）——脚本失败或探针
       失败时回滚用，防止半成品 manifest 让下次启动变 boot 毒药（2026-09-10 教训）
    3) 同步跑官方安装器（双平台共用同一份，零漂移）：
       - Windows：`cmd /c install-all.bat [-Release]`；
       - macOS/Linux：安装器是「bat 壳 + 内嵌 ESM」的多语言文件，壳提取内嵌 JS 用
         便携 Node 执行（见 run_suite_installer；首次自动准备 pnpm、附 cmd 兼容垫片
         兜住 local 通道的 junction 修复调用）。
       捕获 stdout/stderr 全量写日志
    3.5) 探针校验：对清单里的套件依赖逐个用宿主 Node import 其主机侧入口——复现 dsh
       启动的加载路径，把「装完才发现解析断裂」拦在重启之前；失败则回滚 + 报错 + 不重启
    4) 成功 → 写 `installed-suite.json` 标记（含通道）+ 系统通知 + `supervisor::restart_by_mode`
    5) 失败 → 回滚 manifest + `status::fail` + 系统通知 + stderr 尾部透传（≤8 行）

    两通道共享同一套安全网（快照/回滚/探针）与同一把 FlowGate 闸锁；互相切换时
    「以最后一次安装为准」——安装器负责清理另一形态的残留（link: ↔ tarball URL、
    pnpm.overrides 只在 release 形态存在）。

    远程模式由 `tray::entry_visible` 在菜单层隐藏（远程实例装不到本地 dsh）。
*/
pub fn install_digital_twin_suite(app: &tauri::AppHandle, channel: SuiteChannel) {
    let state: tauri::State<crate::AppState> = app.state();
    state.restarting.acquire();
    suite_progress(
        app,
        "show",
        &format!("通道：{}——准备中…", channel.label()),
    );

    // 锁内先准备自有运行时，不能调用会重复 acquire 的 install_runtime。
    let prepare = (|| -> Result<(), String> {
        if *state.mode.lock().unwrap() == "remote" {
            return Err("远程模式不能安装本地数字分身套件，请先切回本地模式".into());
        }
        if runtime::ready_root().is_none() {
            suite_progress(app, "step", "正在准备应用自带 Node/npm/DSH 运行环境…");
            supervisor::stop_child(app);
            *state.origin.lock().unwrap() = None;
            ensure_runtime_locked(app)?;
        }
        suite_progress(app, "step", "正在检查应用自带 pnpm…");
        ensure_pnpm_available()?;
        suite_progress(app, "step", "正在准备 web profile 与自有宿主依赖…");
        ensure_suite_profile()
    })();
    if let Err(e) = prepare {
        let msg = format!("准备应用自带运行环境失败：{e}");
        status::fail(app, &msg);
        suite_progress(app, "fail", &msg);
        notify_digital_twin(app, "数字分身安装失败", &msg);
        if let Some(mut log) = runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[数字分身] {msg}");
        }
        state.restarting.release();
        return;
    }

    // 1) 定位安装器：本地通道走用户目录，生产通道拉官方最新
    let (installer_dir, bat_args, suite_root) = match channel {
        SuiteChannel::Local => {
            let root = match crate::suite_path::read() {
                Some(p) => p,
                None => match crate::suite_path::pick(app) {
                    Some(p) => {
                        if let Err(e) = crate::suite_path::write(&p) {
                            if let Some(mut log) = crate::runtime::open_log_append() {
                                use std::io::Write;
                                let _ = writeln!(log, "[数字分身] 路径持久化失败: {e}");
                            }
                        }
                        p
                    }
                    None => {
                        status::set(app, "已取消：未选择数字分身套件目录");
                        suite_progress(app, "hide", "");
                        state.restarting.release();
                        return;
                    }
                },
            };
            (root.clone(), Vec::new(), Some(root))
        }
        SuiteChannel::Release => {
            let dir = runtime::runtime_root().join("suite-installer");
            status::set(app, "正在获取数字分身套件安装器（GitHub）…");
            suite_progress(app, "step", "正在从 GitHub 获取安装器…");
            if let Err(e) = fetch_suite_installer(&dir, &channel.installer_urls()) {
                let msg = format!("获取套件安装器失败：{e}");
                status::fail(app, &msg);
                suite_progress(app, "fail", &msg);
                notify_digital_twin(app, "数字分身安装失败", &msg);
                state.restarting.release();
                return;
            }
            (dir, vec!["-Release"], None)
        }
    };

    // 2) 校验安装器存在（本地通道：用户选的目录；生产通道：刚拉下来的目录）
    let bat = installer_dir.join("install-all.bat");
    if !bat.is_file() {
        let msg = match channel {
            SuiteChannel::Local => format!(
                "选定的目录不是数字分身套件根（未发现 install-all.bat）：{}",
                installer_dir.display()
            ),
            SuiteChannel::Release => format!(
                "拉取到的安装器不完整（未发现 install-all.bat）：{}",
                installer_dir.display()
            ),
        };
        status::fail(app, &msg);
        suite_progress(app, "fail", &msg);
        notify_digital_twin(app, "数字分身安装失败", &msg);
        state.restarting.release();
        return;
    }

    // 2.5) 行尾规范化：cmd 在 LF-only 批处理上会解析跑飞（详见 normalize_bat_eol 文档）。
    //      生产通道在 fetch 内已做过，此处幂等；本地通道的副本可能来自 Linux 克隆/编辑。
    match normalize_bat_eol(&bat) {
        Ok(true) => {
            if let Some(mut log) = crate::runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(
                    log,
                    "[数字分身] 安装器为 LF-only，已就地规范化为 CRLF（cmd 批处理解析需要）"
                );
            }
        }
        Ok(false) => {}
        Err(e) => {
            status::fail(app, &e);
            suite_progress(app, "fail", &e);
            notify_digital_twin(app, "数字分身安装失败", &e);
            state.restarting.release();
            return;
        }
    }

    // 3) 跑 install-all.bat：cmd /C 包装以支持 bat；DSH_HOME 显式注入，避开脚本
    //    探测 %LOCALAPPDATA%\dsh-desktop-app-data\home 与我们的 runtime 路径不一致的隐患。
    //    装前快照：bat 先改 manifest 再跑 pnpm——pnpm 失败时 manifest 已指向未就位的
    //    依赖，下次启动必崩；快照让失败路径能回到装前状态。
    let home = runtime::app_home();
    let backup_dir = runtime::runtime_root().join("suite-install-backup");
    snapshot_web_profile(&home, &backup_dir);
    status::set(
        app,
        &format!("正在安装数字分身套件（{} 通道）…", channel.label()),
    );
    suite_progress(
        app,
        "step",
        "正在安装插件（下载 Release/链接本地目录 → pnpm install）…首次可能需要 1-2 分钟",
    );
    let output = match run_suite_installer(&installer_dir, &bat, &bat_args) {
        Ok(o) => o,
        Err(e) => {
            // 失败必须清浮层 + 留日志：早期此分支只发系统通知，浮层永久残留，用户
            // 看到的就是「一直卡在准备中」（2026-09-11 实机事故）。
            if let Some(mut log) = crate::runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[数字分身] {e}");
            }
            // 启动安装器就失败时没有可分类的日志行，guardian 不会立案；这里直接
            // 把结构化失败交给青鸟，否则这类信号完全不可见。
            crate::qingniao_bridge::report_install_failure("install-all spawn", &e);
            status::fail(app, &e);
            suite_progress(app, "fail", &e);
            notify_digital_twin(app, "数字分身安装失败", &e);
            state.restarting.release();
            return;
        }
    };

    // 4) 全量日志落盘——install-all.bat 的 link: 阶段、pnpm install 阶段、junction
    //    修复阶段都可能失败，无 stdout/stderr 留证等于让用户盲调
    if let Some(mut log) = crate::runtime::open_log_append() {
        use std::io::Write;
        let _ = writeln!(
            log,
            "\n[数字分身] install-all.bat 退出码={:?}",
            output.status.code()
        );
        if !output.stdout.is_empty() {
            let _ = writeln!(
                log,
                "--- stdout ---\n{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        if !output.stderr.is_empty() {
            let _ = writeln!(
                log,
                "--- stderr ---\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    if !output.status.success() {
        let stdout_text = readable_output(&output.stdout);
        let stderr_text = readable_output(&output.stderr);
        // 取 stderr（空则退 stdout）最后 8 行做错误摘要（太长 status 文本会爆）；
        // 同款"tail N 行"模式在 install_runtime_inner 里用于 npm 错误摘要
        let tail: String = {
            let source = if stderr_text.trim().is_empty() { &stdout_text } else { &stderr_text };
            let lines: Vec<&str> = source.lines().filter(|l| !l.trim().is_empty()).collect();
            let start = lines.len().saturating_sub(8);
            lines[start..].join("\n")
        };
        // bat 先改 manifest 再跑 pnpm：脚本失败时 manifest 可能已指向未就位的
        // 链接（下次启动必崩）——回滚到装前快照，服务留在旧组合上继续跑。
        restore_web_profile(&home, &backup_dir);
        let msg = format!(
            "数字分身安装失败（退出码 {:?}，已回滚 profile 清单）stderr 尾部：{tail}",
            output.status.code()
        );
        status::fail(app, &msg);
        suite_progress(app, "fail", &tail);
        notify_digital_twin(app, "数字分身安装失败", &tail);
        state.restarting.release();
        return;
    }

    // 3.5) 探针校验：对清单里的套件依赖逐个用宿主 Node import 其主机侧入口——复现
    //      dsh 启动的加载路径（link 通道按真实路径解析，缺 @deepseek-ai/<pkg> 会
    //      ERR_MODULE_NOT_FOUND；release 通道则为 pnpm 解出的真实目录）。把
    //      「装完一重启就崩」拦在重启之前：失败则回滚 manifest、不重启、给出精确原因。
    suite_progress(app, "step", "正在校验插件可加载性（防「装完一重启就崩」）…");
    let failures = probe_suite_plugins(&home);
    if !failures.is_empty() {
        restore_web_profile(&home, &backup_dir);
        let msg = format!(
            "数字分身套件安装后校验未通过（已回滚，未重启）：{}",
            failures.join("；")
        );
        status::fail(app, &msg);
        suite_progress(app, "fail", &failures.join("\n"));
        notify_digital_twin(app, "数字分身安装失败", &failures.join(" | "));
        state.restarting.release();
        return;
    }
    suite_progress(app, "step", "插件校验通过，正在重启 DSH 加载套件…");

    // 5) 落 installed-suite.json 标记（diagnostics.rs 后续可读这一项给诊断包）：
    //    - 通道（本地调试 / 生产）——用户看到「改了源码不生效」时先查这里是哪种形态
    //    - 本地调试通道的套件根（让"重装/升级"能默认填好）
    //    - 装好的时间戳
    let marker = crate::runtime::runtime_root().join("installed-suite.json");
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let channel_name = match channel {
        SuiteChannel::Local => "local",
        SuiteChannel::Release => "release",
    };
    let root_field = match &suite_root {
        Some(p) => format!(
            r#""suite_root":"{}","#,
            p.display().to_string().replace('\\', "\\\\")
        ),
        None => String::new(),
    };
    let payload = format!(
        r#"{{"channel":"{channel_name}",{root_field}"installed_at":{}}}"#,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    );
    if let Err(e) = runtime::write_atomic(&marker, payload.as_bytes()) {
        if let Some(mut log) = crate::runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[数字分身] 写 installed-suite.json 失败: {e}");
        }
    }

    status::set(
        app,
        &format!(
            "数字分身套件已安装（{} 通道），正在重启 DSH 让预设物化…",
            channel.label()
        ),
    );
    notify_digital_twin(
        app,
        "数字分身已安装",
        match channel {
            SuiteChannel::Local => "以本地调试形态装入（改源码重启即生效）；DSH 正在重启，约 10-30 秒后就绪",
            SuiteChannel::Release => "以生产形态装入（GitHub Release 构建物）；再点一次本项即可升级到最新 Release。DSH 正在重启，约 10-30 秒后就绪",
        },
    );

    // 6) 重启：让 dsh web 重新加载 11 个插件，物化 digital-twin preset
    //    必须本地模式——远程模式该菜单项已隐藏（tray::entry_visible 守门）。
    //    先释放闸锁再走公开重启流程（restart_by_mode 自己 acquire）：闸锁非重入
    //    （布尔 + Condvar），持锁跨调会自我死锁——首版真实缺陷：装完永远卡在
    //    「正在重启」。与 upgrade_runtime / install_and_start 的编排同款。
    suite_progress(app, "done", "安装完成，正在重启 DSH（约 10-30 秒；期间页面会短暂切到加载页）…");
    state.restarting.release();
    supervisor::restart_by_mode(app);
}

/// 安装进度浮层驱动（页面内 API 由 webview.rs 的 SUITE_PROGRESS_JS 注入）：
/// 壳侧只负责把阶段文案推进去——托盘点击后长时间无可见反馈是用户实测的体验缺口。
/// 页面导航中（导航后文档重建，API 暂不存在）调用是安全的空操作。
fn suite_progress(app: &tauri::AppHandle, method: &str, text: &str) {
    let Some(w) = app.get_webview_window("main") else { return };
    let arg = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    let _ = w.eval(&format!(
        "window.__dshSuiteProgress__&&window.__dshSuiteProgress__.{method}({arg})"
    ));
}

/// 子进程输出 → 可读文本。bat 已 `chcp 65001`，正常路径即 UTF-8；若仍出现大量
/// 替换符（历史版 bat / 非 UTF-8 工具链），显式告诉用户"编码异常、详见日志"，
/// 而不是把乱码原样丢进通知（2026-09-10 用户实测：失败提示全乱码看不懂）。
fn readable_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).to_string();
    if text.matches('\u{FFFD}').count() >= 5 {
        format!("（原始输出编码非 UTF-8，以下可能乱码；完整输出见壳日志）\n{text}")
    } else {
        text
    }
}

/// 系统通知统一封装（tauri-plugin-notification 走 app.notification()；
/// 失败仅记日志，不抛——通知是体验优化而非链路必需）。
fn notify_digital_twin(app: &tauri::AppHandle, title: &str, body: &str) {    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show()
    {
        if let Some(mut log) = crate::runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[数字分身] 系统通知失败: {e}");
        }
    }
}

/* ── D2b 安装安全网：快照/回滚 + 装后解析探针 ──
   背景（2026-09-10 真实事故）：install-all.bat 先改 manifest 再跑 pnpm，pnpm 失败
   时 manifest 已指向未就位的链接 → 下次 dsh 启动必崩；即使脚本成功，junction 链接
   的插件按真实路径解析依赖，其自身 node_modules 缺 @deepseek-ai/<pkg> 时同样在启动时
   ERR_MODULE_NOT_FOUND。两道防线：装前快照（失败回滚）+ 装后探针（拦在重启前）。
   （注：Rust 块注释可嵌套，注释正文里不得出现斜杠星序列——曾因此踩坑。） */

/// web profile 的清单/锁文件路径对（快照与回滚共用同一份清单）。
/// 锁文件位置随 pnpm 布局变化：当前在 `profiles/web/`（profile 自身即项目根，
/// 实测 2026-09-10：`profiles/web/pnpm-lock.yaml` 53KB），历史上在 `profiles/`
/// （工作区根）。两个位置都纳入、不存在的自动跳过——快照必须覆盖真实那一份，
/// 否则回滚只还原 manifest、锁文件仍停在失败态。
fn web_profile_files(home: &std::path::Path) -> [(std::path::PathBuf, &'static str); 3] {
    [
        (home.join("profiles").join("web").join("package.json"), "package.json"),
        (home.join("profiles").join("web").join("pnpm-lock.yaml"), "web-pnpm-lock.yaml"),
        (home.join("profiles").join("pnpm-lock.yaml"), "pnpm-lock.yaml"),
    ]
}

/// 装前快照（覆盖式，单代够用）。任一环节失败只记日志——快照是保险丝不是链路。
fn snapshot_web_profile(home: &std::path::Path, backup: &std::path::Path) {
    if let Err(e) = std::fs::create_dir_all(backup) {
        if let Some(mut log) = crate::runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[数字分身] 快照目录创建失败（回滚不可用）: {e}");
        }
        return;
    }
    for (src, name) in web_profile_files(home) {
        if !src.is_file() {
            continue;
        }
        if let Err(e) = std::fs::copy(&src, backup.join(name)) {
            if let Some(mut log) = crate::runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[数字分身] 快照 {name} 失败（回滚不可用）: {e}");
            }
        }
    }
}

/// 失败回滚：只覆盖快照里存在的文件（装前本就没有的文件不造出来）。
fn restore_web_profile(home: &std::path::Path, backup: &std::path::Path) {
    use std::io::Write;
    // 单测会调用本函数（home/backup 是临时目录），但日志走真实 runtime_root：不加隔离
    // 会把「已回滚」行写进生产日志、进而触发守护「套件安装失败」误立案（2026-09-28）。
    let mut log = if cfg!(test) { None } else { crate::runtime::open_log_append() };
    for (dst, name) in web_profile_files(home) {
        let b = backup.join(name);
        if !b.is_file() {
            continue;
        }
        let outcome = std::fs::copy(&b, &dst);
        if let Some(log) = log.as_mut() {
            match outcome {
                Ok(_) => {
                    let _ = writeln!(log, "[数字分身] 已回滚 {name} 至装前快照");
                }
                Err(e) => {
                    let _ = writeln!(log, "[数字分身] 回滚 {name} 失败: {e}");
                }
            }
        }
    }
}

/// 套件包名判定：安装器的 PLUGINS 清单就是这批（`@dsh-extra/*` 前缀 + `dsh-yuyi`）。
/// 只探测套件自己的包——宿主 harness 包（`@deepseek-ai/*`）由 dsh 自身加载，不在此列。
fn is_suite_package(name: &str) -> bool {
    name.starts_with("@dsh-extra/") || name == "dsh-yuyi"
}

/// 某个套件依赖的安装目录：
/// - `link:` 形态（本地调试通道）→ 链接目标（meta-repo 里的插件目录）；
/// - tarball 形态（生产通道）→ profile 的 node_modules（pnpm 解出的真实目录）。
fn suite_package_dir(home: &std::path::Path, spec: &str, name: &str) -> std::path::PathBuf {
    match spec.strip_prefix("link:") {
        Some(p) => std::path::PathBuf::from(p),
        None => home
            .join("profiles")
            .join("web")
            .join("node_modules")
            .join(name),
    }
}

/// 插件的主机侧入口（dsh 加载构建产物）：exports["."]（字符串或 .default）→
/// main → index.js。浏览器端 "./client" 不在此列——它不经 Node 解析。
fn suite_entry_file(pkg_dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let text = std::fs::read_to_string(pkg_dir.join("package.json"))
        .map_err(|e| format!("读 package.json 失败: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 package.json 失败: {e}"))?;
    let entry = v
        .get("exports")
        .and_then(|e| e.get("."))
        .and_then(|e| {
            if let Some(s) = e.as_str() {
                Some(s.to_string())
            } else {
                e.get("default").and_then(|d| d.as_str()).map(str::to_string)
            }
        })
        .or_else(|| v.get("main").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| "index.js".to_string());
    Ok(pkg_dir.join(entry))
}

/// 探针：用宿主 Node import 插件主机侧入口（与 dsh 启动加载同一条路径）。
/// None=通过；Some=单行失败描述（缺包时附可操作的指引）。
fn probe_suite_plugin(
    node: &std::path::Path,
    name: &str,
    pkg_dir: &std::path::Path,
    profile_dir: &std::path::Path,
) -> Option<String> {
    let entry = match suite_entry_file(pkg_dir) {
        Ok(e) => e,
        Err(e) => return Some(format!("{name}: {e}")),
    };
    let _ = entry; // 前置快筛已给出可读指引；主探针见下
    // 主探针：按**包名**从 profile web 目录导入——完全复现 dsh loader 的解析路径
    //（node_modules 解析 + exports 校验）。此前按入口**文件路径**导入绕过了
    // exports 校验，漏掉 ERR_INVALID_PACKAGE_CONFIG 这类坏 manifest
    //（2026-09-11 实测：dsh-architect exports 混入非点号键，探针通过、dsh 启动即崩）。
    let script = "import(process.argv[1]).then(()=>{},e=>{console.error((e.code??'')+' '+(e.message??''));process.exit(1)})";
    let mut cmd = std::process::Command::new(node);
    cmd.args(["-e", script, name]).current_dir(profile_dir);
    if let Err(e) = runtime::configure_command(&mut cmd) { return Some(e); }
    crate::runtime::no_window(&mut cmd);
    match cmd.output() {
        Err(e) => Some(format!("{name}: 探针进程启动失败: {e}")),
        Ok(o) if o.status.success() => None,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let first = err.lines().next().unwrap_or("未知错误").trim();
            let mut line = format!("{name}: {first}");
            if first.contains("Cannot find package") {
                line.push_str("（插件目录内解析不到该依赖——请更新套件 install-all.bat（新版自动修复），或到该插件目录补 junction 至宿主 store）");
            }
            Some(line)
        }
    }
}

/// 装后校验：对清单里的套件依赖逐个跑入口探针（两个通道共用）。清单读不到 → 通过。
fn probe_suite_plugins(home: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(home.join("profiles").join("web").join("package.json"))
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(deps) = v.get("dependencies").and_then(|d| d.as_object()) else {
        return Vec::new();
    };
    let targets: Vec<(&String, std::path::PathBuf)> = deps
        .iter()
        .filter(|(name, _)| is_suite_package(name))
        .filter_map(|(name, spec)| {
            let spec = spec.as_str()?;
            Some((name, suite_package_dir(home, spec, name)))
        })
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let profile_dir = home.join("profiles").join("web");
    let node = match suite_node_exe() {
        Ok(n) => n,
        Err(e) => return vec![e],
    };
    targets
        .iter()
        .filter_map(|(name, dir)| probe_suite_plugin(&node, name, dir, &profile_dir))
        .collect()
}

/// 生产通道：拉取官方安装器到本地目录（壳不内置副本——套件仓库更新安装器后所有
/// 机器即刻受益，零漂移）。用宿主 Node 做 HTTPS 下载（Node 24 自带 fetch，零新增
/// Rust 依赖），逐个来源尝试（官方 raw → ghfast 镜像），校验嵌入式 JS 标记后落盘。
/// 套件只使用应用自带 Node；缺失必须由安装入口准备，不能借用系统环境掩盖故障。
fn suite_node_exe() -> Result<std::path::PathBuf, String> {
    let portable = runtime::node_exe();
    if portable.is_file() {
        return Ok(portable);
    }
    Err(format!("应用自带 Node 未就绪：{}；请重试安装运行环境", portable.display()))
}

fn fetch_suite_installer(dir: &std::path::Path, urls: &[String]) -> Result<(), String> {
    if urls.is_empty() {
        return Err("未配置安装器来源".to_string());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("创建安装器目录失败: {e}"))?;
    let node = suite_node_exe()?;
    let out = dir.join("install-all.bat");
    // argv: [1]=输出路径, [2..]=候选 URL。校验 JS-START 标记，避免把 404 页面/代理页当安装器。
    // 注意：失败/成功后都用 process.exitCode 交还控制权、让事件循环自然收干——
    // 紧跟 fetch 调 process.exit() 会触发 libuv 断言（win async.c）崩溃退出码非 0，
    // 明明下载成功的文件会被判失败（2026-09-10 实测）。
    let script = r#"const fs=require('fs');const out=process.argv[1];const urls=process.argv.slice(2);
(async()=>{let ok=false;for(const u of urls){try{
const r=await fetch(u,{signal:AbortSignal.timeout(30000)});
if(!r.ok)throw new Error('HTTP '+r.status);
const t=await r.text();const a=t.indexOf('//==JS-START==');const b=t.indexOf('//==JS-END==');
if(a<0||b<=a||!t.slice(a+14,b).trim())throw new Error('安装器内容不完整：缺少有效 JS 起止标记');
fs.writeFileSync(out,t);ok=true;break;
}catch(e){console.error(new URL(u).origin+'：'+(e.message||e)+' '+(e.cause?.code||''));}}
process.exitCode=ok?0:2})()"#;
    let mut cmd = std::process::Command::new(&node);
    // --dns-result-order=ipv4first：Node 的 fetch/undici 默认 IPv6 优先，且不读 Windows
    // 系统代理——受限网络下直连 github.com 会超时 10s（2026-09-10 实测：系统代理已启用
    // 但无 HTTPS_PROXY，加此参数立即 200；PowerShell 因走系统代理一直正常 → 假故障）。
    cmd.arg("--dns-result-order=ipv4first").arg("-e").arg(script).arg(&out);
    for u in urls {
        cmd.arg(u);
    }
    cmd.current_dir(dir);
    runtime::configure_command(&mut cmd)?;
    crate::runtime::no_window(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("下载器启动失败: {e}"))?;
    if !output.status.success() || !out.is_file() {
        let err = String::from_utf8_lossy(&output.stderr);
        let details = err.trim();
        let details = if details.is_empty() { "下载进程未生成有效安装器" } else { details };
        return Err(format!("安装器下载/校验失败（退出码 {:?}）：{details}", output.status.code()));
    }
    // 下载回来的行尾不可信：raw CDN 按 git blob 下发，blob 为 LF 时 cmd 会解析跑飞。
    normalize_bat_eol(&out)?;
    Ok(())
}

/// 把 .bat 的行尾规范化为 CRLF（返回是否发生了改写）。
///
/// 为什么必须：cmd.exe 的批处理解析器在 LF-only 文件上会跑飞——变量展开被粘连成
/// 单个 token、`exit /b` 失效，最终越过脚本末尾执行到 install-all.bat 里的嵌入式
/// JS 文本，表现为满屏「不是内部或外部命令」+ 中文乱码（GBK 被按 UTF-8 读）。
/// 2026-09-10 用户实测的生产通道失败即此：**本地工作区副本是 CRLF（git 检出转换）
/// 所以跑得通，而从 GitHub raw 下载回来是 LF 所以跑不通**。
/// 仓库已用 `.gitattributes` 的 `-text` 让 blob 保留 CRLF；这里再兜一层，
/// 对 CDN 缓存陈旧 / 其他 LF 来源（Linux 上编辑、镜像站）一律免疫。
fn normalize_bat_eol(path: &std::path::Path) -> Result<bool, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取安装器失败: {e}"))?;
    if bytes.contains(&b'\r') {
        return Ok(false); // 已含 CR（CRLF 或混合）：保守不动
    }
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 16);
    for byte in bytes {
        if byte == b'\n' {
            out.push(b'\r');
        }
        out.push(byte);
    }
    std::fs::write(path, out).map_err(|e| format!("规范化安装器行尾失败: {e}"))?;
    Ok(true)
}

/// 提取官方安装器（install-all.bat）内嵌的 JS 段——与 bat 自身的提取器同语义
/// （按 `//==JS-START==` / `//==JS-END==` 标记切割）。安装器是「bat 壳 + 内嵌 ESM」
/// 的多语言文件：Windows 走 cmd，macOS/Linux 由壳提取后用便携 Node 执行同一份逻辑，
/// 双平台单一实现、零漂移。
///
/// Windows 运行时由 cmd 直接执行整个文件，提取函数仅测试与非 Windows 分支使用。
#[cfg_attr(windows, allow(dead_code))]
fn extract_embedded_js(bat_text: &str) -> Result<&str, String> {
    const START: &str = "//==JS-START==";
    const END: &str = "//==JS-END==";
    let start = bat_text
        .find(START)
        .ok_or_else(|| "安装器缺少 //==JS-START== 标记（非官方安装器？）".to_string())?
        + START.len();
    let end = bat_text
        .find(END)
        .ok_or_else(|| "安装器缺少 //==JS-END== 标记（文件被截断？）".to_string())?;
    if end <= start {
        return Err("安装器 JS 段标记顺序异常".to_string());
    }
    Ok(&bat_text[start..end])
}

/// POSIX cmd 兼容垫片：官方安装器修复 link: 依赖时调用 `cmd /c rmdir <path>` 与
/// `cmd /c mklink /J <link> <target>`（Windows junction 特权）。macOS 没有 cmd，
/// 这里提供只覆盖这两个操作的等价物（删符号链接/空目录、建目录符号链接），
/// 其余命令一律非零退出——最小暴露面。
#[cfg(not(windows))]
const CMD_SHIM_SH: &str = r##"#!/bin/sh
# dsh-desktop POSIX cmd 垫片：仅支持 `cmd /c rmdir <path>` 与 `cmd /c mklink /J <link> <target>`。
[ "$1" = "/c" ] || exit 2
shift
op="$1"
shift
case "$op" in
  rmdir)
    p="$1"
    if [ -L "$p" ]; then rm -f -- "$p"; exit 0; fi
    if [ -d "$p" ]; then rmdir -- "$p" 2>/dev/null; exit $?; fi
    exit 1
    ;;
  mklink)
    [ "$1" = "/J" ] || exit 2
    link="$2"; target="$3"
    mkdir -p -- "$(dirname -- "$link")" 2>/dev/null || true
    ln -s -- "$target" "$link" 2>/dev/null || exit 1
    exit 0
    ;;
  *)
    echo "dsh-desktop cmd shim: unsupported: $op" >&2
    exit 2
    ;;
esac
"##;

#[cfg(not(windows))]
fn write_cmd_shim(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    let path = dir.join("cmd");
    std::fs::write(&path, CMD_SHIM_SH)?;
    let mut perms = std::fs::metadata(&path)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms)
}

/// 跑官方套件安装器（双通道共用）：
/// - Windows：`cmd /c install-all.bat <args>`（原路径，行为不变）；
/// - macOS/Linux：提取内嵌 JS 到临时文件 → 便携 Node 执行。argv 约定与 bat 相同
///   （`<repo-root> [flags]`）。环境对齐 bat 头：DSH_HOME 注入（bat 自带的兜底只探测
///   %LOCALAPPDATA%，macOS 会落到 ~/.dsh 装错家）、ipv4 优先、PATH 前置便携 node 的
///   bin（pnpm/corepack 解析）、NODE_USE_ENV_PROXY 透传，另加 cmd 垫片兜住 local
///   通道的 junction 修复调用。
fn run_suite_installer(
    installer_dir: &std::path::Path,
    bat: &std::path::Path,
    bat_args: &[&str],
) -> Result<std::process::Output, String> {
    let home = runtime::app_home();
    #[cfg(windows)]
    {
        let _ = bat;
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/D", "/c", "install-all.bat"])
            .args(bat_args)
            .current_dir(installer_dir)
            .env("DSH_HOME", home.display().to_string())
            // 无 TTY 的 GUI 子进程里，pnpm 10 会以
            // ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY 拒绝清理 node_modules
            // （2026-09-29 实机 1 次、日志可证）。CI=true 让 pnpm 走非交互路径，
            // npm_config_yes 让 npm 不弹确认。
            .env("CI", "true")
            .env("npm_config_yes", "true");
        // 便携 node 目录前置进安装器 PATH + 显式节点路径（2026-09-16 新机故障二段）：
        // 无系统 Node 的机器上，安装器对 node 的解析依赖它自己对桌面布局的探测——
        // 旧版安装器只认 legacy 布局，新布局机器曾报 "Node.js not found"；且生产
        // 通道的安装器经镜像分发，副本可能滞后。壳直接给权威路径与 PATH 前置，
        // 让新旧任何版本的安装器都能解析（旧版首步 where node 即命中）。
        let _ = suite_node_exe()?;
        runtime::configure_command(&mut cmd)?;
        // Windows 系统代理（WinINET）注入 HTTPS_PROXY/HTTP_PROXY（2026-09-16 新机故障三段）：
        // release 探针的 PowerShell 兜底能吃系统代理成功，而安装器内的 pnpm 拉 GitHub
        // Release tarball 不读 WinINET——不注入代理 env 时报
        // "error sending request for url https://github.com/..."。best-effort：
        // 用户已显式设置代理 env 时不覆盖；注册表读取失败不阻断。
        if std::env::var("HTTPS_PROXY").unwrap_or_default().is_empty()
            && std::env::var("HTTP_PROXY").unwrap_or_default().is_empty()
        {
            let query = |value: &str| -> String {
                let mut c = std::process::Command::new("reg");
                c.args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                    "/v",
                    value,
                ]);
                runtime::no_window(&mut c);
                match c.output() {
                    Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
                    Err(_) => String::new(),
                }
            };
            let proxy_enabled = query("ProxyEnable").contains("0x1");
            let raw_server = query("ProxyServer");
            let server = raw_server
                .split("REG_SZ")
                .last()
                .unwrap_or("")
                .trim()
                .to_string();
            if proxy_enabled && !server.is_empty() {
                // ProxyServer 形态两种：`host:port` 或按协议 `http=…;https=…;ftp=…`
                let server = if server.contains(';') {
                    let parts: Vec<&str> = server.split(';').map(str::trim).collect();
                    let https = parts
                        .iter()
                        .find(|s| s.to_ascii_lowercase().starts_with("https="))
                        .map(|s| s.trim_start_matches("https=").to_string());
                    https.unwrap_or_else(|| {
                        parts
                            .first()
                            .map(|s| s.trim_start_matches("http=").to_string())
                            .unwrap_or_default()
                    })
                } else {
                    server
                };
                if !server.is_empty() {
                    let url = if server.contains("://") {
                        server
                    } else {
                        format!("http://{server}")
                    };
                    let _ = cmd.env("HTTPS_PROXY", &url).env("HTTP_PROXY", &url);
                }
            }
        }
        runtime::no_window(&mut cmd);
        return cmd
            .output()
            .map_err(|e| format!("启动 install-all.bat 失败: {e}"));
    }
    #[cfg(not(windows))]
    {
        let text = std::fs::read_to_string(bat).map_err(|e| format!("读取安装器失败: {e}"))?;
        let js = extract_embedded_js(&text)?;
        let node = suite_node_exe()?;
        let node_bin = node
            .parent()
            .unwrap_or(std::path::Path::new(""))
            .to_path_buf();
        let pid = std::process::id();
        let tmp = runtime::runtime_root().join("cache/tmp");
        std::fs::create_dir_all(&tmp).map_err(|e| format!("创建安装器临时目录失败：{e}"))?;
        let js_file = tmp.join(format!("dsh-install-all-{pid}.mjs"));
        std::fs::write(&js_file, js).map_err(|e| format!("写出安装器 JS 失败: {e}"))?;
        let shim_dir = tmp.join(format!("dsh-cmd-shim-{pid}"));
        let shim_ok = write_cmd_shim(&shim_dir).is_ok();
        let sys_path = std::env::var("PATH").unwrap_or_default();
        let path = if shim_ok {
            format!("{}:{}:{}", shim_dir.display(), node_bin.display(), sys_path)
        } else {
            format!("{}:{}", node_bin.display(), sys_path)
        };
        let mut cmd = std::process::Command::new(&node);
        runtime::configure_command(&mut cmd)?;
        cmd.arg(&js_file)
            .arg(installer_dir)
            .args(bat_args)
            .current_dir(installer_dir)
            .env("DSH_HOME", home.display().to_string())
            .env("PATH", path)
            .env("NODE_USE_ENV_PROXY", "1")
            // Same non-interactive contract as the Windows branch (no TTY).
            .env("CI", "true")
            .env("npm_config_yes", "true");
        let opts = std::env::var("NODE_OPTIONS").unwrap_or_default();
        if !opts.contains("--dns-result-order") {
            cmd.env(
                "NODE_OPTIONS",
                format!("{opts} --dns-result-order=ipv4first").trim().to_string(),
            );
        }
        runtime::no_window(&mut cmd);
        let out = cmd
            .output()
            .map_err(|e| format!("启动套件安装器失败: {e}"));
        let _ = std::fs::remove_file(&js_file);
        let _ = std::fs::remove_dir_all(&shim_dir);
        out
    }
}

/// 用自带 DSH 的正式 profile API 初始化，不手写清单、不依赖服务曾成功启动。
/// DSH 0.1.7 已改为运行时解析表，不再物化旧镜像；官方套件安装器仍需要它。
/// 将解析表中的宿主依赖链接到自有 home，保持版本与物理实例一致，不复制包。
fn ensure_suite_profile() -> Result<(), String> {
    let anchor = runtime::dsh_package_dir().ok_or("自带 DSH 未就绪")?.join("package.json");
    let script = r#"
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { join, relative, isAbsolute } from 'node:path';
import { mkdirSync, realpathSync, lstatSync, unlinkSync, symlinkSync } from 'node:fs';
const anchor = process.argv[1], home = process.env.DSH_HOME;
const boot = await import(pathToFileURL(createRequire(anchor).resolve('@deepseek-ai/dsh-app-boot')).href);
const profile = boot.loadProfile('dsh', 'web', anchor, home, { userLayer: false });
const resolveRuntime = boot.createRuntimeResolution ?? boot.createProfileResolutionGeneration;
if (!resolveRuntime) throw new Error('自带 DSH 缺少 profile 解析 API，请升级运行时');
const resolution = await resolveRuntime({ installAnchor: anchor, profile, home });
const owned = realpathSync(process.argv[2]);
const inside = (base, path) => { const r = relative(base, path); return !isAbsolute(r) && r !== '..' && !r.startsWith('..\\') && !r.startsWith('../'); };
const modules = join(home, 'profiles', 'node_modules');
mkdirSync(modules, { recursive: true });
if (!inside(realpathSync(home), realpathSync(modules))) throw new Error('宿主镜像目录指向应用 home 之外');
let count = 0;
for (const entry of resolution.entries.filter(e => e.scope === 'installation')) {
    const target = realpathSync(entry.packageDir);
    if (!inside(owned, target)) throw new Error('宿主依赖不在自带运行时内：' + entry.name);
    const link = join(modules, entry.name);
    if (!inside(modules, link)) throw new Error('非法宿主包名：' + entry.name);
    mkdirSync(join(link, '..'), { recursive: true });
    let existing;
    try { existing = lstatSync(link); } catch (e) { if (e.code !== 'ENOENT') throw e; }
    if (existing) {
        let actual;
        try { actual = realpathSync(link); } catch (e) { if (e.code !== 'ENOENT') throw e; }
        if (actual === target) { count++; continue; }
        if (!existing.isSymbolicLink()) throw new Error('宿主镜像与已有实体目录冲突：' + link);
        unlinkSync(link);
    }
    symlinkSync(target, link, process.platform === 'win32' ? 'junction' : 'dir');
    count++;
}
if (!count) throw new Error('自带 DSH 的宿主依赖解析表为空');
console.log('[数字分身] web profile 已就绪，自有宿主依赖链接：' + count);
"#;
    let mut cmd = Command::new(suite_node_exe()?);
    cmd.args(["--input-type=module", "-e", script]).arg(anchor).arg(active_root().join("node"));
    runtime::configure_command(&mut cmd)?;
    cmd.current_dir(runtime::runtime_root());
    let output = no_window(&mut cmd).output().map_err(|e| format!("初始化 web profile 失败：{e}"))?;
    let mut log = runtime::open_log_append();
    tee_bytes(&mut log, &output.stdout);
    tee_bytes(&mut log, &output.stderr);
    if !output.status.success() {
        return Err(format!("初始化 web profile/宿主依赖失败：{}", readable_output(&output.stderr)));
    }
    Ok(())
}

/// 只检查自带 pnpm 的实体、命令包装器与固定版本；缺失时用自带 npm 安装并复检。
/// 不把系统 PATH 上的 pnpm 当作就绪，不依赖 corepack 临时补装。
pub(crate) fn ensure_pnpm_available() -> Result<(), String> {
    let node = suite_node_exe()?;
    let modules = if cfg!(windows) { "node_modules" } else { "lib/node_modules" };
    let cli = active_root().join("node").join(modules).join("pnpm/bin/pnpm.cjs");
    let wrapper = portable_node_bin_dir().join(if cfg!(windows) { "pnpm.cmd" } else { "pnpm" });
    let ready = || -> bool {
        if !cli.is_file() || !wrapper.is_file() { return false; }
        let mut cmd = Command::new(&node);
        cmd.arg(&cli).arg("--version");
        if runtime::configure_command(&mut cmd).is_err() { return false; }
        no_window(&mut cmd).output().map(|out| {
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == PNPM_VERSION
        }).unwrap_or(false)
    };
    if ready() { return Ok(()); }
    let mut last_err = String::new();
    for registry in npm_registry() {
        let mut cmd = npm_command()?;
        cmd.args(["install", "-g", &format!("pnpm@{PNPM_VERSION}"), "--prefix"])
            .arg(active_root().join("node")).arg(&registry);
        match no_window(&mut cmd).output() {
            Ok(o) if o.status.success() && ready() => return Ok(()),
            Ok(o) => last_err = format!("npm 退出码 {:?}，自带 pnpm 校验未通过：{}", o.status.code(), readable_output(&o.stderr)),
            Err(e) => last_err = format!("npm 启动失败: {e}"),
        }
    }
    Err(format!("应用自带 pnpm 安装失败：{last_err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /* ── 插件救援：脚本编排与结果解析（纯函数；进程内不碰真 profile） ── */

    /// 救援脚本必须把**纯净 bundle 集**传进去、profile 路径按 JSON 转义（Windows 反斜杠
    /// 若直接内联会破坏 JS 字符串），并把结果打成末行 JSON。
    #[test]
    fn sanitize_script_embeds_pure_bundles_and_escapes_paths() {
        let script = sanitize_script(
            r"C:\rt\node_modules\@deepseek-ai\dsh-app-boot\lib\index.js",
            r"C:\rt\home\profiles\web",
        );
        // 纯净集：只有 dsh-base + dsh-web-app（第三方一个都不许留在列表里）
        for b in PURE_WEB_BUNDLES {
            assert!(script.contains(b), "脚本缺少纯净 bundle {b}: {script}");
        }
        assert_eq!(PURE_WEB_BUNDLES.len(), 2);
        // Windows 路径以 JSON 字符串字面量内联：反斜杠必须是转义后的双反斜杠
        assert!(script.contains(r"C:\\rt\\home\\profiles\\web"), "profile 路径未按 JSON 转义");
        // 调的是上游函数名与签名
        assert!(script.contains("sanitizeProfile('dsh'"), "未调用上游 sanitizeProfile");
        assert!(script.contains("pathToFileURL"), "未按 file URL 动态导入（ESM 不走 NODE_PATH）");
    }

    /// 结果解析：成功带/不带备份、上游报错、非 JSON 输出三种形态。
    #[test]
    fn parse_sanitize_result_handles_all_outcomes() {
        assert_eq!(
            parse_sanitize_result("{\"ok\":true,\"backup\":\"/p/cordis.patch.yml.bak-1\"}", "").unwrap(),
            Some("/p/cordis.patch.yml.bak-1".to_string())
        );
        assert_eq!(parse_sanitize_result("{\"ok\":true,\"backup\":null}", "").unwrap(), None);
        // 上游异常被转成 ok:false，壳侧必须报错且带上原文
        let err = parse_sanitize_result("{\"ok\":false,\"error\":\"boom\"}", "").unwrap_err();
        assert!(err.contains("boom"), "错误信息丢了上游原因: {err}");
        // stdout 里可能有杂行：只认最后一行（脚本总能吐一行结果）
        let noisy = "warn: something\n{\"ok\":true,\"backup\":null}";
        assert_eq!(parse_sanitize_result(noisy, "").unwrap(), None);
        // 完全不是 JSON（node 启动失败等）：错误里带上 stderr 前几行
        let err = parse_sanitize_result("", "SyntaxError: bad\nsecond line").unwrap_err();
        assert!(err.contains("SyntaxError"), "错误信息丢了 stderr: {err}");
    }

    /// 需显式提供只读 Node 发行版目录；全部安装与缓存写入 target/test-data。
    #[cfg(windows)]
    #[test]
    #[ignore = "需要 DSH_TEST_NODE_ROOT 指向完整 Node 发行版，并联网准备自带 pnpm"]
    fn owned_toolchain_smoke_without_system_path() {
        let Some(dir) = runtime::tests::isolated_case("install::tests::owned_toolchain_smoke_without_system_path", |dir| {
            fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
                std::fs::create_dir_all(dst).unwrap();
                for entry in std::fs::read_dir(src).unwrap() {
                    let entry = entry.unwrap();
                    if entry.path().is_dir() { copy_tree(&entry.path(), &dst.join(entry.file_name())); }
                    else { std::fs::copy(entry.path(), dst.join(entry.file_name())).unwrap(); }
                }
            }
            let source = PathBuf::from(std::env::var_os("DSH_TEST_NODE_ROOT").expect("缺少测试 Node 发行版路径"));
            let target = runtime::tests::data_base(dir).join("dsh-desktop-app-data/node");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::copy(source.join("node.exe"), target.join("node.exe")).unwrap();
            copy_tree(&source.join("node_modules/npm"), &target.join("node_modules/npm"));
        }) else { return };
        // 子进程内只留下 OS 工具目录，系统 Node/npm/pnpm 一律不可见。
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        std::env::set_var("PATH", std::env::join_paths([
            windows.join("System32"), windows.join("System32/WindowsPowerShell/v1.0"), windows,
        ]).unwrap());
        assert!(suite_node_exe().unwrap().starts_with(&dir));
        let mut npm = npm_command().unwrap();
        npm.args(["config", "get", "prefix"]);
        let output = no_window(&mut npm).output().unwrap();
        assert!(output.status.success(), "{}", readable_output(&output.stderr));
        assert_eq!(std::path::Path::new(String::from_utf8_lossy(&output.stdout).trim()), active_root().join("node"));
        ensure_pnpm_available().expect("无系统 pnpm 时必须安装并校验自带 pnpm");
        ensure_pnpm_available().expect("重复准备必须幂等");

        let mut pnpm = Command::new("cmd");
        pnpm.args(["/D", "/C", "pnpm", "store", "path"]);
        runtime::configure_command(&mut pnpm).unwrap();
        let output = no_window(&mut pnpm).output().unwrap();
        assert!(output.status.success(), "{}", readable_output(&output.stderr));
        let store = String::from_utf8_lossy(&output.stdout);
        assert!(std::path::Path::new(store.trim()).starts_with(runtime::runtime_root()), "pnpm store 泄漏到系统目录：{store}");

        let installer = dir.join("installer with spaces");
        std::fs::create_dir_all(&installer).unwrap();
        let bat = installer.join("install-all.bat");
        std::fs::write(&bat, b"@echo off\r\n\"%DSH_NODE_EXE%\" -e \"console.log(JSON.stringify({node:process.execPath,home:process.env.DSH_HOME,cache:process.env.npm_config_cache}))\"\r\nif errorlevel 1 exit /b 1\r\ncall pnpm --version\r\n").unwrap();
        let output = run_suite_installer(&installer, &bat, &["-Release"]).unwrap();
        assert!(output.status.success(), "{}", readable_output(&output.stderr));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let observed: serde_json::Value = serde_json::from_str(stdout.lines().next().unwrap()).unwrap();
        assert_eq!(std::path::Path::new(observed["node"].as_str().unwrap()), suite_node_exe().unwrap());
        assert_eq!(observed["home"], runtime::app_home().to_str().unwrap());
        assert!(stdout.contains(PNPM_VERSION));

        let fetched = dir.join("fetched");
        assert!(fetch_suite_installer(&fetched, &["data:text/plain,//==JS-START==".into()]).is_err(), "截断安装器不能算下载成功");
        fetch_suite_installer(&fetched, &["data:text/plain,//==JS-START==%0Aconsole.log(1)%0A//==JS-END==".into()]).unwrap();
        assert!(fetched.join("install-all.bat").is_file());

        npm_install_dsh(DSH_VERSION).expect("在私有目录安装 DSH 基线");
        assert!(runtime::ready_root().is_some());
        let manifest = runtime::app_home().join("profiles/web/package.json");
        assert!(!manifest.exists(), "只安装 DSH 包不会创建 web profile");
        ensure_suite_profile().expect("首次安装套件必须自动初始化 profile");
        {
            use std::time::{Duration, Instant};
            let log_path = runtime::runtime_root().join("profile-init-test.log");
            let log = std::fs::File::create(&log_path).unwrap();
            let mut command = dsh_cli_command().unwrap();
            command.args(["web", "--no-open", "--port", "0"])
                .stdin(std::process::Stdio::null())
                .stderr(log.try_clone().unwrap()).stdout(log);
            let mut child = no_window(&mut command).spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(120);
            let result = loop {
                let text = std::fs::read_to_string(&log_path).unwrap_or_default();
                if text.lines().any(|line| line.contains("dsh web: http://127.0.0.1:")) { break Ok(()); }
                if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
                    break Err(format!("profile 初始化未就绪：{text}"));
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            supervisor::kill_tree(child.id());
            let _ = child.wait();
            result.expect("准备后的 DSH 服务必须能正常启动");
        }
        assert!(manifest.is_file(), "套件安装前缺少 web profile 清单");
        assert!(runtime::app_home().join("profiles/node_modules/@deepseek-ai/dsh/package.json").is_file(),
            "套件安装前缺少宿主依赖镜像");
        let before = std::fs::read(&manifest).unwrap();
        ensure_suite_profile().expect("已有 profile 时必须幂等");
        assert_eq!(std::fs::canonicalize(runtime::app_home().join("profiles/node_modules/@deepseek-ai/dsh")).unwrap(),
            std::fs::canonicalize(runtime::dsh_package_dir().unwrap()).unwrap(), "不能另复制一套宿主包");
        assert_eq!(std::fs::read(&manifest).unwrap(), before);

        if std::env::var_os("DSH_TEST_INSTALL_RELEASE").is_some() {
            let dir = runtime::runtime_root().join("suite-installer");
            fetch_suite_installer(&dir, &SuiteChannel::Release.installer_urls()).unwrap();
            let output = run_suite_installer(&dir, &dir.join("install-all.bat"), &["-Release"]).unwrap();
            let mut log = runtime::open_log_append();
            tee_bytes(&mut log, &output.stdout);
            tee_bytes(&mut log, &output.stderr);
            assert!(output.status.success(), "真实 GitHub 套件安装失败：{}\n{}",
                readable_output(&output.stdout), readable_output(&output.stderr));
            assert!(probe_suite_plugins(&runtime::app_home()).is_empty(), "真实套件的导入探针失败");
        }
    }

    #[test]
    fn suite_node_never_falls_back_to_system() {
        let Some(_) = runtime::tests::isolated_case("install::tests::suite_node_never_falls_back_to_system", |_| {}) else { return };
        assert!(suite_node_exe().is_err(), "自带 Node 缺失时不得借用系统 Node");
    }

    #[test]
    fn npm_command_keeps_configuration_inside_application() {
        let Some(_) = runtime::tests::isolated_case("install::tests::npm_command_keeps_configuration_inside_application", |dir| {
            let root = runtime::tests::data_base(dir).join("dsh-desktop-app-data/node");
            let modules = if cfg!(windows) { "node_modules" } else { "lib/node_modules" };
            for file in [root.join(if cfg!(windows) { "node.exe" } else { "bin/node" }),
                root.join(modules).join("npm/bin/npm-cli.js"), root.join("npm.cmd")] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "测试占位").unwrap();
            }
        }) else { return };
        let cmd = npm_command().unwrap();
        assert_eq!(cmd.get_program(), runtime::node_exe().as_os_str());
        let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        for key in ["npm_config_cache", "npm_config_prefix", "npm_config_userconfig", "npm_config_globalconfig", "PNPM_HOME", "COREPACK_HOME"] {
            let value = env.get(std::ffi::OsStr::new(key)).and_then(|v| *v)
                .unwrap_or_else(|| panic!("未隔离 {key}"));
            assert!(std::path::Path::new(value).starts_with(runtime::runtime_root()), "{key} 必须在应用目录内");
        }
    }

    /// 只有「精确钉在给定版本上的 @deepseek-ai/dsh-*」才算数：范围、路径、别的发布者的包都不算。
    #[test]
    fn official_deps_are_found_only_when_pinned_exactly() {
        let package_json = r#"{
            "name": "web", "private": true,
            "dependencies": {
                "@deepseek-ai/dsh-wecom": "0.2.3-alpha.4",
                "@deepseek-ai/dsh-feishu": "0.2.3-alpha.4",
                "@deepseek-ai/dsh-tencent-docs": "^0.2.3",
                "@deepseek-ai/dsh-tencent-meeting": "file:../x.tgz",
                "@deepseek-ai/dsh-other": "0.2.3-alpha.3",
                "@dsh-extra/dsh-twin": "file:../../.suite-tarballs/dsh-twin-latest.tgz",
                "dsh-yuyi": "file:../../.suite-tarballs/dsh-yuyi-latest.tgz",
                "other-plugin": "1.2.3"
            }
        }"#;
        let pins = official_deps_pinned_to(package_json, "0.2.3-alpha.4");
        assert_eq!(
            pins,
            vec![
                ("@deepseek-ai/dsh-feishu".to_string(), "0.2.3-alpha.4".to_string()),
                ("@deepseek-ai/dsh-wecom".to_string(), "0.2.3-alpha.4".to_string()),
            ]
        );
        assert!(official_deps_pinned_to(package_json, "0.3.0-alpha.1").is_empty());
        assert!(official_deps_pinned_to("{ not json", "0.2.3-alpha.4").is_empty());
        assert!(official_deps_pinned_to(r#"{"name":"web"}"#, "0.2.3-alpha.4").is_empty());
    }

    /// `--no-open` 的判定扫的是 `dsh-web-app` 包 `lib` 下的全部 JS 源码：读到了却没有才是「不支持」
    /// （镜像滞后给的旧包）；一份都没读到等于无从判断；文档与依赖里的同名碰巧不算。
    #[test]
    fn no_open_is_judged_from_the_package_sources() {
        let dir = std::env::temp_dir().join(format!("dsh-desktop-no-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lib = dir.join("lib");
        let put = |rel: &str, text: &str| {
            let file = lib.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };

        assert_eq!(package_mentions_no_open(&lib), None, "lib 不存在：无从判断");
        std::fs::create_dir_all(&lib).unwrap();
        assert_eq!(package_mentions_no_open(&lib), None, "没有 JS 源码：无从判断");

        // 已装 0.3.0-alpha.1 的 lib/startup.js 第 25 行（选项定义所在）
        put(
            "startup.js",
            "return new Command().name(\"dsh --profile web\").option(\"--host <host>\", \"bind address\")\
             .option(\"--no-open\", \"do not open the Web UI in the default browser\");",
        );
        assert_eq!(package_mentions_no_open(&lib), Some(true));

        std::fs::remove_file(lib.join("startup.js")).unwrap();
        // 已装 0.3.0-alpha.1 的 lib/index.js 第 184 行（提示语里提到了它）
        put("index.js", "console.log(\"dsh web: opening the default browser; pass --no-open to disable\");");
        assert_eq!(package_mentions_no_open(&lib), Some(true));

        std::fs::remove_file(lib.join("index.js")).unwrap();
        put("startup.js", "return new Command().name(\"dsh --profile web\").option(\"--host <host>\", \"bind address\");");
        put("README.md", "pass --no-open to disable");
        put("node_modules/dep/index.js", "const x = '--no-open';");
        assert_eq!(package_mentions_no_open(&lib), Some(false), "读到源码却没有 = 旧包不支持");

        put("sub/dir/cli.mjs", ".option('--no-open')");
        assert_eq!(package_mentions_no_open(&lib), Some(true), "定义挪到子目录、换成 mjs 也看得到");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 判定读的是运行时树里真实在位的那份包：嵌套布局优先于平铺布局；包不在或源码读不出时
    /// 无从判断，按支持（不触发重装）；真的旧包才报不支持。以前这里是起一个 `dsh web --help`
    /// 等它退出——2026-12-12 真机上它从不结束，每次启动白等 30 秒。
    #[test]
    fn web_supports_no_open_reads_the_installed_web_app_package() {
        const NAME: &str = "install::tests::web_supports_no_open_reads_the_installed_web_app_package";
        const STARTUP: &str = ".option(\"--no-open\", \"do not open the Web UI in the default browser\")";
        const INDEX: &str = "console.log(\"dsh web: opening the default browser; pass --no-open to disable\");";
        const STALE: &str = ".option(\"--host <host>\", \"bind address\")";
        let Some(_) = runtime::tests::isolated_case(NAME, |dir| {
            // 运行时就绪与否只看这三个文件在不在
            let root = runtime::tests::data_base(dir).join("dsh-desktop-app-data");
            let node = root.join("node");
            let (node_exe, modules) = if cfg!(windows) {
                (node.join("node.exe"), node.join("node_modules"))
            } else {
                (node.join("bin/node"), node.join("lib/node_modules"))
            };
            for file in [node_exe, modules.join("npm/bin/npm-cli.js"), modules.join("@deepseek-ai/dsh/lib/bin.js")] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "").unwrap();
            }
        }) else {
            return;
        };
        let package = runtime::dsh_package_dir().expect("隔离的运行时应已就绪");
        let nested = package.join("node_modules/@deepseek-ai/dsh-web-app/lib");
        let hoisted = package.parent().unwrap().join("dsh-web-app/lib");
        let put = |dir: &Path, file: &str, text: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(file), text).unwrap();
        };

        assert!(web_supports_no_open(), "包还不在：无从判断，按支持，不触发重装");
        put(&hoisted, "index.js", INDEX);
        assert!(web_supports_no_open(), "平铺布局的 index.js 里提到了这个选项");
        put(&nested, "startup.js", STALE);
        assert!(!web_supports_no_open(), "嵌套的那份优先：它的选项里没有 --no-open");
        put(&nested, "index.js", INDEX);
        assert!(web_supports_no_open(), "同一份包里另一份源码提到了它");
        std::fs::remove_file(nested.join("index.js")).unwrap();
        std::fs::remove_file(nested.join("startup.js")).unwrap();
        assert!(web_supports_no_open(), "嵌套位置没有可读的源码时看平铺布局");
        std::fs::remove_dir_all(hoisted.parent().unwrap()).unwrap();
        assert!(web_supports_no_open(), "哪里都没有可读的源码：无从判断，按支持");
    }

    /// 对着本机真实安装的运行时树只读核对（默认跳过；不设环境变量时什么都不做，不碰真实文件）：
    /// `DSH_TEST_REAL_RUNTIME=1 cargo test web_supports_no_open_against_the_real_runtime -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn web_supports_no_open_against_the_real_runtime() {
        if std::env::var("DSH_TEST_REAL_RUNTIME").as_deref() != Ok("1") {
            return;
        }
        let package = runtime::dsh_package_dir().expect("本机应有已就绪的便携运行时");
        let web_app = package.join("node_modules").join("@deepseek-ai").join("dsh-web-app");
        let found = package_mentions_no_open(&web_app.join("lib"));
        eprintln!(
            "dsh {}：{} 的 lib 提到 --no-open = {found:?}",
            installed_dsh_version().as_deref().unwrap_or("?"),
            web_app.display()
        );
        assert_eq!(found, Some(true), "真实运行时的 dsh-web-app/lib 里应能看到 --no-open");
        assert!(web_supports_no_open());
    }

    /// 核心版本变化后官方插件随核心对齐：只动钉在旧核心版本上的 `@deepseek-ai/dsh-*`，命令是官方的
    /// `plugin --profile <p> add <包>@<新核心版本>`；官方命令失败的保持原样并报告；命令「成功」但
    /// 依赖声明没变的不算对齐；范围 / 路径 / 别的发布者的依赖，以及没钉旧版本的 profile，都不碰。
    #[test]
    fn aligning_official_plugins_follows_the_core() {
        const NAME: &str = "install::tests::aligning_official_plugins_follows_the_core";
        const WEB: &str = r#"{"name":"web","dependencies":{"@deepseek-ai/dsh-feishu":"0.2.3-alpha.4","@deepseek-ai/dsh-tencent-docs":"0.2.3-alpha.4","@deepseek-ai/dsh-wecom":"0.2.3-alpha.4","@dsh-extra/dsh-twin":"file:../../.suite-tarballs/a.tgz","@deepseek-ai/dsh-tencent-meeting":"^0.2.3","other":"1.0.0"}}"#;
        const PLAIN: &str = r#"{"name":"plain","dependencies":{"@deepseek-ai/dsh-feishu":"0.3.0-alpha.1","other":"1.0.0"}}"#;
        let Some(_) = runtime::tests::isolated_case(NAME, |dir| {
            let profiles = runtime::tests::data_base(dir).join("dsh-desktop-app-data/home/profiles");
            for (name, text) in [("web", WEB), ("plain", PLAIN)] {
                std::fs::create_dir_all(profiles.join(name)).unwrap();
                std::fs::write(profiles.join(name).join("package.json"), text).unwrap();
            }
        }) else {
            return;
        };
        let profiles = vec!["plain".to_string(), "web".to_string()];
        let change = CoreChange { from: "0.2.3-alpha.4".into(), to: "0.3.0-alpha.1".into(), cleared: profiles.clone() };

        let pinned = pinned_official_plugins(&profiles, &change.from);
        assert_eq!(pinned.len(), 1, "只有 web 钉了旧核心版本的官方插件：{pinned:?}");
        assert_eq!(pinned[0].0, "web");
        let names: Vec<&str> = pinned[0].1.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, ["@deepseek-ai/dsh-feishu", "@deepseek-ai/dsh-tencent-docs", "@deepseek-ai/dsh-wecom"]);
        assert!(pinned_official_plugins(&profiles, "").is_empty(), "不知道旧核心版本时不对齐");

        // 假的官方命令：记录每次调用。模仿真机的两点（2026-12-12 用 0.3.0-alpha.1 实测）：
        // ① 插件目录刚清空后的第一条命令会把其余旧版插件一并装回，被兼容性检查拒绝并回滚——
        //    什么都不改、退出码非零；此后已在 node_modules 里的旧版插件只告警。
        // ② feishu 真的改依赖声明；tencent-docs「成功」却什么都不做；wecom 失败（没有同版本的发布件）。
        let mut calls = Vec::new();
        let mut installed = false;
        let profiles_dir = dsh_home().join("profiles");
        let mut run = |profile: &str, spec: &str| -> OfficialOutcome {
            calls.push(format!("{profile} add {spec}"));
            if !installed {
                installed = true;
                return (false, "dsh: installation rejected: Plugin X is incompatible with dsh 0.3.0-alpha.1\ndsh: restored package.json, pnpm-lock.yaml, and node_modules.".to_string());
            }
            let (pkg, version) = spec.rsplit_once('@').expect("包@版本");
            let path = profiles_dir.join(profile).join("package.json");
            match pkg {
                "@deepseek-ai/dsh-tencent-docs" => (true, String::new()),
                "@deepseek-ai/dsh-wecom" => (false, "dsh: installation rejected: no matching version\nERR_PNPM 404".to_string()),
                _ => {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let next = text.replace(&format!("\"{pkg}\":\"0.2.3-alpha.4\""), &format!("\"{pkg}\":\"{version}\""));
                    std::fs::write(&path, next).unwrap();
                    (true, String::new())
                }
            }
        };
        let (aligned, failed) = align_pinned_with(&pinned, &change.to, &mut run);
        assert_eq!(
            calls,
            vec![
                "web add @deepseek-ai/dsh-feishu@0.3.0-alpha.1",
                "web add @deepseek-ai/dsh-tencent-docs@0.3.0-alpha.1",
                "web add @deepseek-ai/dsh-wecom@0.3.0-alpha.1",
                "web add @deepseek-ai/dsh-feishu@0.3.0-alpha.1",
                "web add @deepseek-ai/dsh-tencent-docs@0.3.0-alpha.1",
                "web add @deepseek-ai/dsh-wecom@0.3.0-alpha.1",
            ],
            "逐个走官方命令，第一遍没对齐的第二遍重试；没钉旧版本的 profile 不发命令"
        );
        assert_eq!(aligned, vec!["web：@deepseek-ai/dsh-feishu@0.3.0-alpha.1".to_string()], "第一条被拒的 feishu 在第二遍对齐");
        assert_eq!(failed.len(), 2, "{failed:?}");
        assert!(failed[0].starts_with("web：@deepseek-ai/dsh-tencent-docs 仍是 0.2.3-alpha.4") && failed[0].contains("依赖声明没有变"), "{}", failed[0]);
        assert!(failed[1].starts_with("web：@deepseek-ai/dsh-wecom 仍是 0.2.3-alpha.4") && failed[1].contains("installation rejected"), "{}", failed[1]);

        let web = std::fs::read_to_string(profiles_dir.join("web/package.json")).unwrap();
        assert!(web.contains(r#""@deepseek-ai/dsh-feishu":"0.3.0-alpha.1""#), "{web}");
        assert!(web.contains(r#""@deepseek-ai/dsh-tencent-docs":"0.2.3-alpha.4""#) && web.contains(r#""@deepseek-ai/dsh-wecom":"0.2.3-alpha.4""#), "没对齐的保持原样：{web}");
        assert!(web.contains(r#""@dsh-extra/dsh-twin":"file:../../.suite-tarballs/a.tgz""#) && web.contains(r#""@deepseek-ai/dsh-tencent-meeting":"^0.2.3""#) && web.contains(r#""other":"1.0.0""#), "别的依赖不动：{web}");
        assert_eq!(std::fs::read_to_string(profiles_dir.join("plain/package.json")).unwrap(), PLAIN);

        // 通知文案：说清核心从哪到哪、哪些跟上了、哪些没有
        let notice = align_notice(&change, &aligned, &failed);
        assert!(notice.contains("DSH 核心 0.2.3-alpha.4 → 0.3.0-alpha.1") && notice.contains("已把 1 个官方插件更新到与新核心同版本"), "{notice}");
        assert!(notice.contains("web：@deepseek-ai/dsh-feishu@0.3.0-alpha.1") && notice.contains("2 个官方插件没有对齐") && notice.contains("新核心会跳过它们"), "{notice}");
        // 没有钉旧核心版本的官方插件：什么都不做，也不去准备 pnpm
        let none = CoreChange { from: "0.9.9".into(), to: "0.3.0-alpha.1".into(), cleared: profiles.clone() };
        assert_eq!(align_official_plugins(&profiles, &none), (Vec::new(), Vec::new()));
    }

    /// 行尾规范化：LF-only 就地改写成 CRLF（cmd 需要）；已是 CRLF 时幂等不动。
    #[test]
    fn normalize_bat_eol_rewrites_only_lf() {
        let dir = std::env::temp_dir().join(format!("dsh-eol-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let lf = dir.join("lf.bat");
        std::fs::write(&lf, b"@echo off\nset RC=\nexit /b %RC%\n").unwrap();
        assert!(normalize_bat_eol(&lf).unwrap(), "LF-only 应被改写");
        let bytes = std::fs::read(&lf).unwrap();
        assert_eq!(bytes.iter().filter(|b| **b == b'\r').count(), 3, "三行都应补上 CR");
        assert!(!normalize_bat_eol(&lf).unwrap(), "已是 CRLF：再调必须幂等");

        let crlf = dir.join("crlf.bat");
        std::fs::write(&crlf, b"@echo off\r\nexit /b 0\r\n").unwrap();
        let before = std::fs::read(&crlf).unwrap();
        assert!(!normalize_bat_eol(&crlf).unwrap(), "CRLF 不应被改动");
        assert_eq!(std::fs::read(&crlf).unwrap(), before, "CRLF 必须逐字节原样保留");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 乱码降级：正常 UTF-8 原样返回；大量替换符（非 UTF-8 工具链输出）时
    /// 显式提示编码异常，而不是把乱码当错误原因丢给用户（2026-09-10 实测）。
    #[test]
    fn readable_output_flags_non_utf8() {
        assert_eq!(readable_output("安装成功".as_bytes()), "安装成功");
        let gbk_like: Vec<u8> = vec![0xB0, 0xA1, 0xB0, 0xA1, 0xB0, 0xA1, 0xB0, 0xA1, 0xB0, 0xA1, 0xB0, 0xA1];
        let text = readable_output(&gbk_like);
        assert!(text.contains("编码非 UTF-8"), "非 UTF-8 输出应显式标注: {text}");
    }

    /// 套件包名判定 + 双通道目录解析：
    /// link:（本地调试）→ 链接目标；tarball URL（生产）→ profile node_modules。
    #[test]
    fn suite_package_resolution_covers_both_channels() {
        assert!(is_suite_package("@dsh-extra/dsh-memory"));
        assert!(is_suite_package("dsh-yuyi"));
        assert!(!is_suite_package("@deepseek-ai/dsh-tools"));
        assert!(!is_suite_package("esbuild"));

        let home = std::path::PathBuf::from("C:/home");
        assert_eq!(
            suite_package_dir(&home, "link:E:/code/nodejs/dsh/dsh-memory", "@dsh-extra/dsh-memory"),
            std::path::PathBuf::from("E:/code/nodejs/dsh/dsh-memory")
        );
        assert_eq!(
            suite_package_dir(
                &home,
                "https://github.com/lomehong/dsh-memory/releases/latest/download/dsh-memory-latest.tgz?release=v0.1.1",
                "@dsh-extra/dsh-memory"
            ),
            home.join("profiles").join("web").join("node_modules").join("@dsh-extra/dsh-memory")
        );
    }

    /// 生产通道安装器来源：两条候选（官方 raw + 镜像）顺序稳定，且都带缓存击穿参数
    /// （raw 的 CDN 缓存会让刚修好的安装器拉不到，`?cb=` 强制回源）。
    #[test]
    fn release_channel_has_installer_sources() {
        let urls = SuiteChannel::Release.installer_urls();
        assert_eq!(urls.len(), 2, "应有官方 raw 与镜像两条来源");
        assert!(urls[0].starts_with("https://raw.githubusercontent.com/lomehong/digital-twin/"));
        assert!(urls[1].contains("ghfast.top"));
        assert!(urls.iter().all(|u| u.contains("?cb=")), "两条来源都必须带缓存击穿参数: {urls:?}");
        assert!(SuiteChannel::Local.installer_urls().is_empty(), "本地通道用用户目录里的安装器");
        assert_eq!(SuiteChannel::Local.label(), "本地调试");
        assert!(SuiteChannel::Release.label().contains("生产"));
        // 空来源必须明确失败而不是静默跳过
        assert!(fetch_suite_installer(std::path::Path::new("."), &[]).is_err());
    }

    /// 官方安装器是「bat 壳 + 内嵌 ESM」：提取器必须与 bat 自身的标记切割同语义，
    /// 缺失/乱序标记要明确报错（双平台共用同一份官方实现的关键装载点）。
    #[test]
    fn extract_embedded_js_slices_between_markers() {
        let sample = "cmd header\r\n//==JS-START==\nconsole.log('hi');\n//==JS-END==\r\ncmd tail";
        assert_eq!(extract_embedded_js(sample).unwrap(), "\nconsole.log('hi');\n");
        assert!(extract_embedded_js("no markers at all").is_err());
        assert!(extract_embedded_js("//==JS-END== x //==JS-START==").is_err());
    }

    /// cmd 垫片契约（仅 POSIX）：只覆盖 rmdir 与 mklink /J 两个操作、其余非零退出——
    /// 官方安装器 local 通道的 junction 修复依赖这两个调用在 macOS 上可用。
    #[cfg(not(windows))]
    #[test]
    fn cmd_shim_covers_only_rmdir_and_mklink() {
        let s = CMD_SHIM_SH;
        assert!(s.contains("\"/c\""), "缺少 /c 解析");
        assert!(s.contains("rmdir)"), "缺少 rmdir 分支");
        assert!(s.contains("mklink)"), "缺少 mklink 分支");
        assert!(s.contains("ln -s"), "mklink 未映射为符号链接");
        assert!(s.contains("exit 2"), "未覆盖的命令必须非零退出");
    }

    /// 跨平台装载契约（仅 POSIX）：run_suite_installer 必须提取内嵌 JS、按 bat 约定
    /// 传 argv（`<installer-dir> [flags]`）、注入 DSH_HOME、并把 cmd 垫片放进 PATH——
    /// 用假安装器把观察到的 argv/env 落盘断言，不碰任何真实状态。
    #[cfg(not(windows))]
    #[test]
    fn run_suite_installer_executes_embedded_js_with_bat_conventions() {
        if !runtime::node_exe().exists() {
            return; // 无便携运行时的裸环境跳过（提取逻辑已有独立单测）
        }
        let dir = std::env::temp_dir().join(format!("dsh-runner-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("observed.json");
        let js = format!(
            "import {{ writeFileSync }} from 'node:fs';\nwriteFileSync({out:?}, JSON.stringify({{ root: process.argv[2], flags: process.argv.slice(3), home: process.env.DSH_HOME, path: process.env.PATH }}));\n",
            out = out.display().to_string()
        );
        std::fs::write(
            dir.join("install-all.bat"),
            format!("@echo off\r\nrem header\r\n//==JS-START==\n{js}//==JS-END==\r\nrem tail\r\n"),
        )
        .unwrap();
        let result = run_suite_installer(&dir, &dir.join("install-all.bat"), &["-Release"]);
        let o = result.expect("runner 应能启动安装器");
        assert!(o.status.success(), "stderr: {}", String::from_utf8_lossy(&o.stderr));
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(v["root"].as_str().unwrap(), dir.to_str().unwrap());
        assert_eq!(v["flags"], serde_json::json!(["-Release"]));
        assert!(v["home"].as_str().unwrap().ends_with("home"));
        assert!(
            v["path"].as_str().unwrap().contains("dsh-cmd-shim-"),
            "cmd 垫片未进入 PATH"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 入口解析：exports["."] 字符串 / 对象.default / main / 全无 → index.js。
    #[test]
    fn suite_entry_file_resolution_variants() {
        let dir = std::env::temp_dir()
            .join(format!("dsh-entry-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |text: &str| std::fs::write(dir.join("package.json"), text).unwrap();

        write(r#"{"main":"lib/index.js"}"#);
        assert_eq!(suite_entry_file(&dir).unwrap(), dir.join("lib/index.js"));

        write(r#"{"exports":{".":"./lib/main.js"}}"#);
        assert_eq!(suite_entry_file(&dir).unwrap(), dir.join("./lib/main.js"));

        write(r#"{"exports":{".":{"types":"./lib/types/index.d.ts","default":"./lib/index.js"}}}"#);
        assert_eq!(suite_entry_file(&dir).unwrap(), dir.join("lib/index.js"));

        write(r#"{"exports":{".":{"types":"./lib/types/index.d.ts"}},"main":"lib/fallback.js"}"#);
        assert_eq!(suite_entry_file(&dir).unwrap(), dir.join("lib/fallback.js"));

        write(r#"{"name":"no-entry"}"#);
        assert_eq!(suite_entry_file(&dir).unwrap(), dir.join("index.js"));

        // 损坏 JSON → Err 而非 panic
        write("{ not json");
        assert!(suite_entry_file(&dir).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 写探测：全新目录（不存在）应创建 cordis.yml 空文件并成功；已存在文件应
    /// 以 WRITE 打开成功。失败路径（权限拒绝）在 CI 文件系统上不可稳定构造，只验证
    /// 成功路径与落盘副作用（空文件对 dsh compose 无害，会被整写覆盖）。
    #[test]
    fn probe_profile_write_creates_and_opens() {
        let stamp = format!("dsh-probe-test-{}", std::process::id());
        let dir = std::env::temp_dir().join(&stamp).join("profiles").join("web");
        probe_profile_write_at(&dir).expect("全新目录探测应成功");
        let file = dir.join("cordis.yml");
        assert!(file.exists(), "探测应留下 cordis.yml 空文件（compose 会整写覆盖）");
        probe_profile_write_at(&dir).expect("已存在文件探测应成功");
        std::fs::remove_dir_all(std::env::temp_dir().join(&stamp)).ok();
    }

    /// 快照/回滚回环：快照后改动原件，回滚必须逐字恢复；装前缺失的文件回滚不造。
    #[test]
    fn snapshot_and_restore_roundtrip() {
        let stamp = format!("dsh-snap-test-{}", std::process::id());
        let home = std::env::temp_dir().join(&stamp).join("home");
        let backup = std::env::temp_dir().join(&stamp).join("backup");
        let profile_dir = home.join("profiles").join("web");
        std::fs::create_dir_all(&profile_dir).unwrap();
        std::fs::create_dir_all(home.join("profiles")).unwrap();
        std::fs::write(profile_dir.join("package.json"), "{\"v\":1}").unwrap();
        std::fs::write(home.join("profiles").join("pnpm-lock.yaml"), "lockfile: true").unwrap();

        snapshot_web_profile(&home, &backup);
        // 装后状态：原件被改动
        std::fs::write(profile_dir.join("package.json"), "{\"v\":2,\"poisoned\":true}").unwrap();
        std::fs::write(home.join("profiles").join("pnpm-lock.yaml"), "lockfile: changed").unwrap();

        restore_web_profile(&home, &backup);
        assert_eq!(
            std::fs::read_to_string(profile_dir.join("package.json")).unwrap(),
            "{\"v\":1}"
        );
        assert_eq!(
            std::fs::read_to_string(home.join("profiles").join("pnpm-lock.yaml")).unwrap(),
            "lockfile: true"
        );

        // 装前缺失 lock 的场景：回滚不得把它造出来
        let stamp2 = format!("dsh-snap-test2-{}", std::process::id());
        let home2 = std::env::temp_dir().join(&stamp2).join("home");
        let backup2 = std::env::temp_dir().join(&stamp2).join("backup");
        std::fs::create_dir_all(home2.join("profiles").join("web")).unwrap();
        std::fs::write(home2.join("profiles/web/package.json"), "{}").unwrap();
        snapshot_web_profile(&home2, &backup2);
        restore_web_profile(&home2, &backup2);
        assert!(!home2.join("profiles/pnpm-lock.yaml").exists());

        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(&stamp));
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(&stamp2));
    }

    /// POSIX 权限自愈：644 → 600，600/缺失不动作。（win 开发机无 POSIX 位，测试随 CI mac 跑）
    #[cfg(unix)]
    #[test]
    fn enforce_owner_mode_heals_group_readable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("dsh-perm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".credentials.yaml");
        std::fs::write(&path, "deepseek:\n  apiKey: sk-test\n").unwrap();
        let mut loose = std::fs::metadata(&path).unwrap().permissions();
        loose.set_mode(0o644);
        std::fs::set_permissions(&path, loose).unwrap();

        assert!(enforce_owner_mode(&path));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // 已合规 → 不再动作
        assert!(!enforce_owner_mode(&path));
        // 缺失文件 → 不动作
        assert!(!enforce_owner_mode(&dir.join("nope.yaml")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// keep-alive 补丁核心：锚点注入一次、幂等、锚点缺失/多命中拒绝。
    #[test]
    fn patch_keepalive_contents_injects_once_and_is_idempotent() {
        let src = "this.server = createServer((req, res) => {});\n\t\t\tthis.server.listen(this.config.port, this.config.host, () => {";
        let patched = patch_keepalive_contents(src).expect("合法锚点应注入成功");
        assert!(patched.contains("keepAliveTimeout = 65000"));
        assert!(patched.contains("headersTimeout = 66000"));
        // 只在 listen 前注入一次，原锚点语句保留
        assert_eq!(patched.matches("this.server.listen(this.config.port").count(), 1);
        // 幂等：已打补丁的内容再处理 → None
        assert!(patch_keepalive_contents(&patched).is_none());
        // 锚点缺失/多命中 → None（上游改版容错，绝不盲改）
        assert!(patch_keepalive_contents("no anchor here").is_none());
        let two = format!("{src}\n{src}");
        assert!(patch_keepalive_contents(&two).is_none());
    }

    #[test]
    fn version_triple_strips_prerelease_and_build_suffixes() {
        assert_eq!(version_triple("0.1.1-rc.2"), Some((0, 1, 1)));
        assert_eq!(version_triple("0.1.2-alpha.1"), Some((0, 1, 2)));
        assert_eq!(version_triple("0.1.2"), Some((0, 1, 2)));
        assert_eq!(version_triple("1.2.3+build.5"), Some((1, 2, 3)));
        assert_eq!(version_triple("junk"), None);
    }

    /* ── 预发布感知版本比较（升级通道择新） ── */
    #[test]
    fn cmp_versions_orders_prereleases_semver_style() {
        use std::cmp::Ordering::*;
        // 真实故障方向：latest(rc.1) 反超 alpha 通道钉死的 alpha.5
        assert_eq!(cmp_versions("0.1.2-rc.1", "0.1.2-alpha.5"), Greater);
        assert_eq!(cmp_versions("0.1.2-alpha.5", "0.1.2-rc.1"), Less);
        // 正式版 > 同三元组任何预发布
        assert_eq!(cmp_versions("0.1.2", "0.1.2-rc.1"), Greater);
        assert_eq!(cmp_versions("0.1.2-rc.1", "0.1.2"), Less);
        // 三元组优先于预发布段
        assert_eq!(cmp_versions("0.1.3-alpha.1", "0.1.2-rc.9"), Greater);
        // rc 字母序 > alpha；同段数字按数值
        assert_eq!(cmp_versions("1.0.0-beta.2", "1.0.0-alpha.10"), Greater);
        assert_eq!(cmp_versions("1.0.0-alpha.10", "1.0.0-alpha.9"), Greater);
        // 相等与 build 元数据忽略
        assert_eq!(cmp_versions("1.2.3-rc.1", "1.2.3-rc.1"), Equal);
        assert_eq!(cmp_versions("1.2.3+build.7", "1.2.3"), Equal);
    }

    /* ── npm allow-scripts 拦截清单解析 ── */
    #[test]
    fn parses_allow_scripts_skipped_packages_from_real_warning_block() {
        let output = "\
npm warn deprecated node-domexception@1.0.0: Use your platform's native DOMException instead\n\
\n\
added 520 packages in 28s\n\
\n\
npm warn allow-scripts 5 packages have install scripts not yet covered by allowScripts:\n\
npm warn allow-scripts   @deepseek-ai/dsh-subprocess-local@0.1.2-rc.1 (postinstall: node scripts/ensure-spawn-helper.mjs)\n\
npm warn allow-scripts   koffi@3.2.1 (install: node ./cnoke.cjs -P . -D src/koffi --prebuild --release)\n\
npm warn allow-scripts   node-pty@1.2.0-beta.15 (install: node scripts/prebuild.js || node-gyp rebuild; postinstall: node scripts/post-install.js)\n\
npm warn allow-scripts   @google/genai@1.52.0 (preinstall: echo 'preinstall: no-op')\n\
npm warn allow-scripts   protobufjs@7.6.6 (postinstall: node scripts/postinstall)\n\
npm warn allow-scripts\n\
npm warn allow-scripts Run `npm install -g --allow-scripts=@deepseek-ai/dsh-subprocess-local,koffi,node-pty,@google/genai,protobufjs` to allow these scripts once, or `npm config set allow-scripts=… --location=user` to allow them for all global installs.\n\
";
        assert_eq!(
            parse_allow_scripts_skipped(output),
            vec![
                "@deepseek-ai/dsh-subprocess-local",
                "koffi",
                "node-pty",
                "@google/genai",
                "protobufjs"
            ]
        );
    }

    #[test]
    fn allow_scripts_parse_ignores_unrelated_output_and_dedups() {
        assert!(parse_allow_scripts_skipped("added 5 packages\nnpm warn cleanup foo").is_empty());
        // 同包出现两次只留一份（npm install 与 rebuild 输出拼接场景）
        let twice = "npm warn allow-scripts   koffi@3.2.1 (install: x)\n\
                     npm warn allow-scripts   koffi@3.2.1 (install: x)\n";
        assert_eq!(parse_allow_scripts_skipped(twice), vec!["koffi"]);
    }

    /* ── ETARGET 发布窗口期诊断（2026-09-29 0.2.0-rc.2 残缺发布真实故障） ── */
    #[test]
    fn etarget_diagnosis_flags_missing_spec_from_real_output() {
        // 真实输出形态（官方源失败，2026-09-29 18:13 日志原文）
        let output = "\
npm warn ERESOLVE overriding peer dependency\n\
npm error code ETARGET\n\
npm error notarget No matching version found for @deepseek-ai/dsh-client-ui-settings-account@0.2.0-rc.2.\n\
npm error notarget In most cases you or one of your dependencies are requesting a package version that doesn't exist.\n\
npm error A complete log of this run can be found in: cache\\npm\\_logs\\debug-0.log\n\
";
        let d = diagnose_etarget_failure(output).expect("ETARGET 输出应生成诊断");
        assert!(d.starts_with(PUBLISH_WINDOW_PREFIX), "诊断必须带固定前缀: {d}");
        assert!(d.contains("@deepseek-ai/dsh-client-ui-settings-account@0.2.0-rc.2"));
        assert!(d.contains("升级 DSH 运行时"), "须给出可操作指引: {d}");
        assert!(is_publish_window_error(&d));
    }

    #[test]
    fn etarget_diagnosis_dedups_and_folds_long_lists() {
        let output = "\
npm error notarget No matching version found for @a/one@1.0.0.\n\
npm error notarget No matching version found for @a/one@1.0.0.\n\
npm error notarget No matching version found for @b/two@2.0.0\n\
npm error notarget No matching version found for @c/three@3.0.0.\n\
npm error notarget No matching version found for @d/four@4.0.0.\n\
";
        let d = diagnose_etarget_failure(output).expect("应生成诊断");
        // 去重后 4 条：只列前 3 个 + 计数，避免 status 文案爆长
        assert!(d.contains("@a/one@1.0.0"));
        assert!(d.contains("@b/two@2.0.0"));
        assert!(d.contains("@c/three@3.0.0"));
        assert!(d.contains("4 个"));
        assert!(!d.contains("@d/four@4.0.0"));
    }

    #[test]
    fn non_etarget_failures_stay_generic_and_non_retryable() {
        // 网络/其他错误不得误判为发布窗口期（重试只针对 ETARGET）
        assert!(diagnose_etarget_failure(
            "npm error network request to https://registry.npmmirror.com failed\nnpm error code ENOTFOUND"
        )
        .is_none());
        let generic = "npm 退出码非零（详见日志）";
        assert!(diagnose_etarget_failure("npm error code E404").is_none());
        assert!(!is_publish_window_error(generic));
    }

    /// npm 失败文案必须带出错误码；访问被拒时给出可操作提示，其它失败不乱提示。
    #[test]
    fn npm_failure_text_surfaces_the_code_and_hints_only_on_access_refusal() {
        // 2026-12-02 实机形态：未提权启动时 npm 写 cache\npm 被拒，界面此前只有「详见日志」
        let eperm = "npm warn Unknown env config\nnpm error code EPERM\nnpm error syscall open\n\
                     npm error path C:\\x\\cache\\npm\\_cacache\\tmp\\abc\nnpm error errno EPERM\n";
        let t = npm_failure_text(eperm);
        assert!(t.contains("EPERM") && t.contains("_cacache"), "{t}");
        assert!(t.contains("管理员身份运行"), "{t}");
        assert!(is_access_refused(&failure_summary(eperm)));
        // 2026-12-12 真机形态：旧运行时的电脑操作共享服务还开着，npm 挪不了它的 exe。这不是
        // 写入被拒——以管理员身份运行照样报——文案里不能再出现提权提示
        let ebusy = "npm error code EBUSY\nnpm error syscall rename\n\
                     npm error path C:\\x\\node_modules\\@deepseek-ai\\dsh-cua-windows\\native\\bin\\win-x64\n\
                     npm error errno -4082\n";
        let b = npm_failure_text(ebusy);
        assert!(b.contains("EBUSY") && b.contains("dsh-cua-windows"), "{b}");
        assert!(b.contains("占用") && !b.contains("管理员身份运行"), "{b}");
        assert!(!is_access_refused(&failure_summary(ebusy)));
        assert!(is_file_in_use(&failure_summary(ebusy)));
        let other = npm_failure_text("npm error code E404\nnpm error 404 Not Found");
        assert!(other.contains("E404") && !other.contains("管理员身份运行"), "{other}");
        assert_eq!(npm_failure_text(""), "npm 退出码非零：无输出");
    }

    #[test]
    fn extract_dist_tag_parses_real_registry_payloads() {
        // 2026-11-30 实测两源 `/-/package/@deepseek-ai%2Fdsh/dist-tags` 返回形态：
        // npmmirror 紧凑单行；npmjs 带缩进换行
        let npmmirror = r#"{"next":"0.2.2-rc.2","latest":"0.2.2-rc.1","alpha":"0.2.3-alpha.3"}"#;
        assert_eq!(extract_dist_tag(npmmirror, "alpha").as_deref(), Some("0.2.3-alpha.3"));
        assert_eq!(extract_dist_tag(npmmirror, "latest").as_deref(), Some("0.2.2-rc.1"));
        assert_eq!(extract_dist_tag(npmmirror, "next").as_deref(), Some("0.2.2-rc.2"));
        let npmjs = "{\n  \"latest\": \"0.2.2-rc.5\",\n  \"alpha\": \"0.2.3-alpha.2\"\n}";
        assert_eq!(extract_dist_tag(npmjs, "alpha").as_deref(), Some("0.2.3-alpha.2"));
        assert_eq!(extract_dist_tag(npmmirror, "no-such-tag"), None);
        assert_eq!(extract_dist_tag("not json at all", "alpha"), None);
    }

    #[test]
    fn format_query_failure_keeps_stderr_head_for_diagnosis() {
        // npm 错误块的 code/syscall/path 就在头部 3 行——排查故障靠它们
        let stderr = "npm error code EPERM\nnpm error syscall open\nnpm error path C:\\cache\\tmp\\x\nnpm error More lines that must be dropped";
        let d = format_query_failure("alpha", stderr);
        assert!(d.contains("npm view alpha"), "{d}");
        assert!(d.contains("EPERM"), "{d}");
        assert!(!d.contains("must be dropped"), "只保留头部 3 行: {d}");
        // 空 stderr 退化为旧文案（不产出空泛括号）
        assert_eq!(format_query_failure("latest", "  \n "), "npm view latest 退出码非零");
    }

    #[test]
    fn guard_blocks_next_minor_line_allows_current() {
        // 0.2.0/0.2.1/0.2.2/0.2.3 系列放行（2026-09-27～2026-11-22 历次核查：
        // dsh-* 子包精确钉版、集成面八项全存活；rc.3 复查 78/78、alpha.2 复查
        // 83/83、alpha.3/rc.1/rc.2 复查 82/82、0.2.2-rc.3/rc.5 复查 83/83、
        // 0.2.3-alpha.1/alpha.2 复查 85/85 钉版发布完整；rc.1 真机冒烟待补）
        assert!(version_triple("0.2.0-rc.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.0").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.1-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.1-rc.3").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.1-rc.4").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.1-rc.5").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-alpha.3").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-rc.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-rc.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-rc.3").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-rc.4").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.2-rc.5").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.3-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.3-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.3-alpha.3").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.2.3").unwrap() <= DSH_MAX_ADAPTED);
        // 0.3.0 线（2026-12-12 复查 alpha.1、12-13 复查 rc.1 后放行）：预发布与正式都在适配线内
        assert!(version_triple("0.3.0-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.3.0-rc.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.3.0").unwrap() <= DSH_MAX_ADAPTED);
        // 0.1.x 全系列 ≤ (0,2,3)：放行（历史基线都在适配线内）
        assert!(version_triple("0.1.7-rc.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.8").unwrap() <= DSH_MAX_ADAPTED);
        // 0.4.0 线（2026-12-23 复查 alpha.1 后放行；跨小版本线，DSH_MAX_ADAPTED 升到 (0,4,0)）：
        // 预发布与正式都在适配线内
        assert!(version_triple("0.4.0-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.4.0-rc.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.4.0").unwrap() <= DSH_MAX_ADAPTED);
        // 0.4.1 线（2027-01-01 复查 alpha.1、alpha.2 后放行；跨小版本线，DSH_MAX_ADAPTED 升到 (0,4,1)）：
        // 预发布与正式都在适配线内
        assert!(version_triple("0.4.1-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.4.1-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.4.1").unwrap() <= DSH_MAX_ADAPTED);
        // 预发布段按其所属三元组参与比较：0.4.2-alpha 起视为需要壳配套适配——必须拦
        // （三元组护栏只认到线：更低的小版本线随适配线抬高一并放行）
        assert!(version_triple("0.4.2-alpha.1").unwrap() > DSH_MAX_ADAPTED);
        assert!(version_triple("0.4.2").unwrap() > DSH_MAX_ADAPTED);
        assert!(version_triple("0.5.0").unwrap() > DSH_MAX_ADAPTED);
        // 0.1.6 系列（含 alpha/正式）≤ 当前适配线：放行（2026-09-09 评估
        // 11 个依赖包零 diff，零破坏后放行）
        assert!(version_triple("0.1.6-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.6").unwrap() <= DSH_MAX_ADAPTED);
        // 0.1.5 系列（含 alpha/正式/rc）放行
        assert!(version_triple("0.1.5-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.5-rc.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.5").unwrap() <= DSH_MAX_ADAPTED);
        // 0.1.6 系列放行（2026-09-08 多角色评估 + alpha.1/alpha.2 真机验证）
        assert!(version_triple("0.1.6-alpha.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.6-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        // 0.1.3/0.1.4 历史线同样放行（评估确认无破坏面）
        assert!(version_triple("0.1.3-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.4").unwrap() <= DSH_MAX_ADAPTED);
        // 0.1.2 系列（含 alpha/rc/正式）放行
        assert!(version_triple("0.1.2-alpha.2").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.2-rc.1").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.2").unwrap() <= DSH_MAX_ADAPTED);
        // 旧 0.1.1.x 也放行
        assert!(version_triple("0.1.1-rc.3").unwrap() <= DSH_MAX_ADAPTED);
        assert!(version_triple("0.1.1").unwrap() <= DSH_MAX_ADAPTED);
    }

    /// 基线常量必须落在壳适配线内——否则全新首装/强制重装会装出被 supervisor
    /// 启动预检拦截的运行时（打不开，见 docs/lessons/2026-09-15）。基线 bump 时
    /// 此断言防止只改 DSH_VERSION 却漏抬 DSH_MAX_ADAPTED 的漂移。
    #[test]
    fn baseline_version_within_adapted_line() {
        let triple = version_triple(DSH_VERSION)
            .unwrap_or_else(|| panic!("基线版本无法解析三元组: {DSH_VERSION}"));
        assert!(
            triple <= DSH_MAX_ADAPTED,
            "基线 {DSH_VERSION} 超出壳适配线 {DSH_MAX_ADAPTED:?}，需同步抬升 DSH_MAX_ADAPTED"
        );
    }

    /// 2026-09-16 真实故障回归：Windows 曾误前置 `node\bin`（不存在的目录），
    /// 无系统 Node 的机器上 npm 生命周期脚本（koffi 的 `cmd /c node cnoke.cjs`）
    /// 解析不到 node → 安装失败。前置目录必须等于 node_exe 的父目录。
    #[test]
    fn portable_node_bin_dir_matches_node_exe_parent() {
        let node_exe = runtime::node_exe();
        let dir = portable_node_bin_dir();
        assert_eq!(Some(dir.as_path()), node_exe.parent());
        if cfg!(windows) {
            assert!(!dir.ends_with("bin"), "Windows 便携布局不应指向 node\\bin: {}", dir.display());
        } else {
            assert!(dir.ends_with("bin"), "Unix 便携布局应在 node/bin 下: {}", dir.display());
        }
    }
}
