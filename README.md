# new-ruffle — 通用定制 Ruffle 桌面引擎

基于 [Ruffle](https://github.com/ruffle-rs/ruffle) v0.8.0 的通用魔改桌面引擎仓库。
工作区版本保持 0.8.0,许可证保持 MIT OR Apache-2.0(见 LICENSE.md),与上游一致。

- 上游主页:https://ruffle.rs
- 本仓库:https://github.com/lllcc666/new-ruffle
- 引擎仓工作规范(新对话冷启动):AGENTS.md
- 跨项目接入与移植手册:docs/INTEGRATION.md
- 构建/测试脚本:scripts/import-env.ps1、scripts/build-desktop.ps1、scripts/test-engine.ps1

本仓库不是某个单一游戏的专用壳,而是把原有的宿主嵌入、性能与内存调优能力
整理成通用、文档化的桌面引擎:Ruffle 桌面播放器可独立运行,也可被任意原生
宿主窗口以子窗口方式嵌入,并通过环境变量 + Windows 消息协议与宿主通信。

## 功能概览 (Overview)

- 独立桌面播放器:直接打开本地 SWF 文件,或通过 URL 在线加载 Flash 内容;
- 通用宿主嵌入:父窗口 HWND 传入后,播放器以无装饰子窗口运行,
  支持宿主持久化尺寸调整、后台内存模式与区域截屏回调;
- 全部行为差异都收敛为 RUFFLE_* 环境变量,零硬编码场景参数。

## 通用性能优化与内存治理 (Performance & memory governance)

以下能力均来自本仓库的通用代码路径,全部可用环境变量调节(见下方完整表):

- 后台内存模式(宿主消息触发):正常速率继续离屏渲染,只抑制对隐藏窗口的
  present;播放器渲染器收紧空闲 GPU 内存边界;进入后台 3 秒后一次性裁剪
  工作集;回到前台立即恢复并重绘。可重复发送同一状态也不会重复触发副作用,
  但始终回执已生效状态,避免宿主等待丢失的确认。
- Socket 预算:网络处理按时间预算与单帧动作数双重封顶,防止恶意/异常内容
  让单帧长时间阻塞主循环。
- 位图内存治理:CPU 位图总预算(MB)、冷资源驻留帧数、CPU 位图主动逐出
  (设为 0 可关闭该逐出策略做 A/B 对照)。
- GC 预算:增量 GC 按毫秒预算分摊,降低长帧尖刺。
- GPU 诊断与块大小:可选的周期性 wgpu 内存报告;wgpu 内存块大小仅在显式
  设置时手动覆盖,默认走自动策略。
- 图形后端探测:严格模式把探测结果钉在用户请求的后端上。
- AVM2 剖析:可选的按帧剖析输出(帧数可设),默认关闭。
- AVM2 快路径:byteArray.length 的热点读取走存储长度直读,跳过属性解析链。
- 堆统计:可选跟踪分配器(_live/peak 计数),仅在显式开启或单元测试时启用。
- 日志轮转:日志文件超过上限后轮转为 .1 备份,上限可调,避免无限增长。

## 使用方法 (Usage)

播放本地 SWF:

    ruffle_desktop.exe <本地SWF路径>

播放在线 SWF(示意;参数按播放器 CLI 为准):

    ruffle_desktop.exe https://example.com/game.swf --spoof-url https://example.com/ --socket-allow example.com:443

说明:--spoof-url 指定内容感知到的来源地址;--socket-allow 显式放行
目标主机与端口,未放行的网络访问会被拒绝。

## 宿主嵌入与 IPC 协议 (Host embedding & IPC)

### 启用嵌入

宿主应先创建好一个子视口窗口(例如 STATIC 控件),再以该窗口的 HWND
(十进制整数)设置环境变量 RUFFLE_HOST_PARENT_HWND 后启动播放器。
引擎启动阶段会校验句柄(IsWindow);无效时以错误
Invalid or unavailable host parent window 退出;窗口在启动阶段中途失效时
以 Host parent window became invalid during startup 报告。
未设置该变量时,播放器是普通独立窗口,行为与上游一致。

注意:结果消息(post 到父窗口)发送给该视口的父窗口(GetParent),
GetParent 失败时回退到视口本身;回执的 wParam 携带本进程 PID,
宿主可用它把回执映射到具体会话。

### Windows 消息(WM_APP = 0x8000)

| 消息 | 值 | 方向 | 参数 |
| --- | --- | --- | --- |
| WM_HOST_RESIZE | WM_APP + 0x431 (0x8431) | 宿主 -> 引擎 | wParam = 宽度(1..65535), lParam = 高度(1..65535) |
| WM_HOST_CAPTURE_REGION | WM_APP + 0x432 (0x8432) | 宿主 -> 引擎 | 无参数;从环境变量读取路径与区域 |
| WM_HOST_CAPTURE_DONE | WM_APP + 0x433 (0x8433) | 引擎 -> 宿主 | wParam = PID, lParam = 1 成功 / 0 失败 |
| WM_HOST_SET_BACKGROUND | WM_APP + 0x434 (0x8434) | 宿主 -> 引擎 | wParam != 0 进入后台, == 0 回到前台 |
| WM_HOST_BACKGROUND_APPLIED | WM_APP + 0x435 (0x8435) | 引擎 -> 宿主 | wParam = PID, lParam = 1 后台 / 0 前台 |

### 区域截屏 (Region capture)

宿主发送 WM_HOST_CAPTURE_REGION 后,引擎读取:

- RUFFLE_HOST_CAPTURE_PATH:输出文件路径(不能为空);
- RUFFLE_HOST_CAPTURE_RECT:截取区域,未设置 / 空 / full 表示整个视口。

RUFFLE_HOST_CAPTURE_RECT 支持三种形式:

1. px:<x>,<y>,<w>,<h> — 按表面像素坐标截取,w、h 必须大于 0,
   并被钳制到表面范围内,钳制后为空则失败;
2. <ref_w>,<ref_h>,<x>,<y>,<w>,<h> — 参考舞台坐标,按表面高度比缩放:
   每项以 round(表面高度 * 数值 / ref_h) 四舍五入(保持历史精确像素),
   然后把宽/高钳制到剩余表面范围,钳制后为 0 则失败;
3. 格式非法时记录警告日志并以失败回执结束(lParam = 0)。

截图文件二进制格式(写入成功后由截屏完成消息通知):

    u32 LE 宽度 + u32 LE 高度 + RGBA8 像素(行主序,长度 = w*h*4)

文件以临时文件 + 重命名的方式原子落盘。

### 弹窗标题与崩溃日志

- RUFFLE_HOST_TITLE:文件/消息对话框标题;去掉首尾空白后非空才生效,
  否则使用默认标题 Ruffle。
- Cookie:CLI --cookie 优先,环境变量 RUFFLE_HOST_COOKIE 兜底(trim 非空);
  支持裸多对 Cookie(锚定 origin 根路径)、单行与多行 RFC 6265 Set-Cookie
  (保留 Domain/Path/Secure 作用域);凭据绝不输出到任何日志。
- ExternalInterface:--dummy-external-interface 让 available 为 true,并以
  --referer(依次回退 --spoof-url、实际 SWF URL)的页面地址响应
  window.location.href,其余方法仅 warn 并返回 undefined,避免 Error #2067。
- [ruffle-host-panic]:嵌入模式下未捕获 panic 的单行记录前缀,
  包含 pid、UTC/本地时间、位置与消息;写入 RUFFLE_HOST_PANIC_LOG
  指定文件(同步落盘),未指定或写入失败时输出到 stderr,进程以 101 退出。

## 全部 RUFFLE_* 环境变量 (Environment reference)

| 变量 | 用途 | 默认/备注 |
| --- | --- | --- |
| RUFFLE_HOST_PARENT_HWND | 宿主父视口 HWND(十进制),启用嵌入 | 未设置 = 独立窗口 |
| RUFFLE_HOST_PANIC_LOG | 崩溃记录输出文件 | 未设置时写 stderr |
| RUFFLE_HOST_CAPTURE_PATH | 区域截屏输出路径 | 截屏时必填且非空 |
| RUFFLE_HOST_CAPTURE_RECT | 截屏区域规格(见上) | 未设置/空/full = 全屏 |
| RUFFLE_HOST_TITLE | 对话框标题 | 未设置/空白 = Ruffle |
| RUFFLE_HOST_COOKIE | 登录会话 Cookie(裸多对/单行或多行 Set-Cookie) | CLI --cookie 优先;trim 非空生效;裸对锚定 origin 根路径,Set-Cookie 保留 Domain/Path/Secure;仅计数入日志 |
| RUFFLE_HOST_USER_AGENT | 覆盖默认 User-Agent | trim 非空生效;未设置保持默认 `Ruffle/<版本> (https://ruffle.rs)` |
| RUFFLE_LOG_HTTP | HTTP 脱敏诊断开关(1/true) | 开启后成功请求也打 info;失败与非 2xx 始终 warn;只记方法/状态码/无查询串 URL |
| RUFFLE_HOST_OBJECT_ID | ExternalInterface.objectID 返回值 | trim 非空生效;配合 --dummy-external-interface;未设置时为 null |
| RUFFLE_HOST_EI_DEFAULT | dummy EI 未知调用回退(empty→空字符串) | 未设置保持 undefined 兼容语义 |
| RUFFLE_AVM2_PROFILE | 启用 AVM2 逐帧剖析 | 默认关闭 |
| RUFFLE_AVM2_PROFILE_FRAMES | 剖析保留帧数 | 仅剖析开启时有效 |
| RUFFLE_BITMAP_BUDGET_MB | CPU 位图预算,单位 MB | 代码默认 192 |
| RUFFLE_COLD_RESOURCE_FRAMES | 冷资源驻留帧数 | 代码默认 1800 |
| RUFFLE_EVICT_CPU_BITMAPS | 是否逐出 CPU 位图;0 = 关闭 | 非 0/未设置 = 开启 |
| RUFFLE_GC_BUDGET_MS | 每帧增量 GC 毫秒预算 | 未设置走默认预算 |
| RUFFLE_GPU_REPORT | 周期性 wgpu 内存报告开关(1/true) | 默认关闭 |
| RUFFLE_GRAPHICS_STRICT | 严格图形后端探测(1/true) | 默认自动探测 |
| RUFFLE_HEAP_STATS | 启用跟踪分配器堆统计 | 默认关闭(测试除外) |
| RUFFLE_MAX_LOG_BYTES | 日志轮转上限,单位字节 | 默认 16 MiB |
| RUFFLE_SOCKET_BUDGET_MS | Socket 单帧时间预算,单位毫秒 | 未设置走默认预算 |
| RUFFLE_SOCKET_MAX_ACTIONS | Socket 单帧动作数上限 | 未设置走默认上限 |
| RUFFLE_WGPU_BLOCK_MIB | wgpu 内存块大小覆盖,单位 MiB | 未设置 = 自动 |

提示:除非调试需要,建议不要同时打开剖析与堆统计,两者都有额外开销;
在线内容场景下按需收紧 socket 预算与位图预算。

## 本地构建 (Build)

前置条件:Rust 工具链(rustup,stable;工作区 edition = 2024,需要较新的
rustc)。Windows 上构建桌面版:

    .\scripts\build-desktop.ps1                       # release(默认),输出到 artifacts\desktop-release\
    .\scripts\build-desktop.ps1 -Profile debug -Offline
    .\scripts\build-desktop.ps1 -Profile release -OutputDir <输出目录>
    .\scripts\build-desktop.ps1 -Profile release -Offline -CheckReuse   # 签名命中时零重编复用
    .\scripts\build-desktop.ps1 -Profile release -OutputExe <目标exe路径>

脚本行为:输出 ruffle_desktop.exe 与 provenance.json(标准字段:product、
version、profile、target、offline、recipe_commit、source_dirty、
cargo_lock_sha256、rustc_version、runtime_sha256、built_at_utc、executable)。
支持 -Profile(debug/release)、-Target(默认 x86_64-pc-windows-msvc,与共享缓存
的 <target>/<profile> 目录对齐)、-OutputDir/-OutputExe、-Offline;
除非 -Force,既有产物签名(recipe_commit+rustc_version+runtime_sha256+dirty 标记)
与当前配方一致时直接复用零重编(-CheckReuse 显式声明该意图)。校验方法见
docs/INTEGRATION.md 第 6 节。

### 复用共享 Cargo 缓存(可选,本地专用)

仓库根目录的 .ruffle-local-env.ps1 已被 .gitignore 忽略,供本机单独构建时
复用共享 rustup/Cargo/目标缓存,避免重复下载与全量重编:

    $env:RUSTUP_HOME = Join-Path $env:TEMP '<你的共享rustup子目录>'
    $env:CARGO_HOME = '<本机共享CARGO_HOME>'
    $env:CARGO_TARGET_DIR = '<本机共享目标目录>'
    $env:PATH = '<工具链bin目录>;' + $env:PATH

build-desktop.ps1 与 test-engine.ps1 都先自动 dot-source
scripts/import-env.ps1 统一导入该文件(模板见 .ruffle-local-env.example.ps1,
仅占位路径);CI 与其他机器无需该文件。注意共享 CARGO_TARGET_DIR 会让增量
编译跨仓库复用产物,首次构建前请确认目录可写、磁盘空间充足;
严禁用默认空缓存新建平行 target/。一秒确认见 scripts/import-env.ps1 -Check。

在线构建:仓库根目录的 .github/workflows/build-desktop-windows.yml 提供
Windows x64 工作流(push 到 main 或手动触发),调用同一脚本构建并上传
ruffle-desktop-win64 artifact。

## 仓库结构 (Layout)

- core/ — Ruffle 核心(AVM1/AVM2、播放器、网络、位图等),调优逻辑在此;
- desktop/ — 桌面播放器前端(窗口、宿主嵌入、截屏、日志、崩溃记录);
- render/ — wgpu / canvas / webgl 等渲染后端;
- swf/、flv/、wstr/、video/、frontend-utils/、exporter/、scanner/、web/ — 上游其余工作区成员;
- tools/asc、tools/fuzzer、tools/stub-report — 工具成员;
- tests/ — 集成测试代码(仓内未包含大型 swfs 夹具目录);
- scripts/ — import-env.ps1(共享缓存发现)、build-desktop.ps1(构建/复用)、test-engine.ps1(测试);
- AGENTS.md — 新对话冷启动规范;docs/INTEGRATION.md — 跨项目接入与移植手册。

工作区成员与依赖关系保持不变,根 Cargo.toml 仅仓库地址不同;
Cargo.lock 与 .cargo/config.toml 有意保持原样以利离线缓存命中。

## 许可证 (License)

本仓库依据 MIT OR Apache-2.0 发布,与上游 Ruffle 一致,详见 LICENSE.md。
感谢 Ruffle 贡献者们的工作。
