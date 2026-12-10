# INTEGRATION.md — 通用多游戏接入与移植手册

本引擎为所有接入项目服务的通用底座:Ruffle v0.8.0 桌面播放器 + 通用宿主嵌入
与 IPC + 通用性能/内存调优开关。项目差异(游戏地址、参数、Cookie、坐标等)
只存在于各消费项目自己的仓库与启动配置中,引擎仓保持零特化。
缓存发现与构建纪律见 AGENTS.md;引擎参数总览见 README.md。

## 1. 接入前:发现共享编译缓存

在任意新项目仓根目录执行(定位引擎根后 dot-source 导入脚本):

```powershell
pwsh -NoProfile -File <引擎根>/scripts/import-env.ps1 -Check
. <引擎根>/scripts/import-env.ps1
```

- <引擎根> 的发现顺序:环境变量 `RUFFLE_ENGINE_ROOT` → 同级目录 `../new-ruffle`
  → 消费项目中显式配置的路径;
- `scripts/import-env.ps1` 保证:调用方已设变量优先,其次未入库的
  `.ruffle-local-env.ps1` 补全缺项,最后 `RUFFLE_ENGINE_ROOT` 默认为引擎根;
- 构建与测试只能经引擎仓的 `scripts/build-desktop.ps1` 与
  `scripts/test-engine.ps1`(内部固定 `--offline --locked`,桌面构建固定
  `--target x86_64-pc-windows-msvc`),严禁新建平行 `target/` 缓存。

## 2. 模式 A:本地 SWF 桌面客户端

1. 用引擎脚本构建播放器并拿到 `ruffle_desktop.exe`(可选 `-OutputExe`):

   ```powershell
   .\scripts\build-desktop.ps1 -Profile release -Offline -OutputExe .\out\ruffle_desktop.exe
   ```

2. 独立启动本地文件(闪存参数 -P、基准 --base、来源伪装 --spoof-url 均可叠加):

   ```text
   ruffle_desktop.exe <local-swf-path> --base <base-url> -Pkey=value --spoof-url <线上SWF的URL>
   ```

   说明:`--spoof-url` 覆写的是 AS 看到的**根 SWF URL**(`loaderInfo.url`),仅当本地
   文件冒充线上 SWF 时才传该线上 SWF 的 URL;不要传 HTML 页面地址。相对资源解析
   由 `--base` 决定(未传时为 SWF 自身位置)。

3. 需要原生宿主窗口(无边框嵌入画面、后台省电、区域截屏)时,宿主按第 4 节
   IPC 协议接入:设置 `RUFFLE_HOST_PARENT_HWND` 启动子进程,并按消息表驱动。

## 3. 模式 B:在线网页 Flash 游戏桌面客户端

WebView2 负责官方网页登录,原生播放器负责 Flash 画面,两者经启动参数交接:

1. 宿主(WebView2 容器)打开官方游戏页完成登录,停留在游戏页;
2. 宿主从当前页面 DOM / SWFObject 嵌入参数中提取交接数据:
   SWF 地址、页面 URL、基准 URL、flashvars、`Referer`,以及登录会话 Cookie;
3. 宿主创建子视口窗口,以环境变量 `RUFFLE_HOST_PARENT_HWND` 启动原生播放器:

   ```text
   ruffle_desktop.exe <swf-url> --base <base-url> --referer <page-url> -Pkey=value --tcp-connections deny --socket-allow <game-host:port>
   ```

   URL 语义(重要):直接加载远端 SWF 时**省略 `--spoof-url`**——`stage.loaderInfo.url`
   自动就是真实 SWF URL;不要把 HTML 页面地址传给 `--spoof-url`(它覆写的是根 SWF URL)。
   页面来源经 `--referer <page-url>` 传递,未设 `--spoof-url` 时引擎自动以 referer
   作为 `Security.pageDomain` 的页面来源;`--base` 只影响相对资源解析(取其目录)。
   仅加载本地补丁 SWF 时才用 `--spoof-url <线上SWF的URL>`。
   页游若调用 `ExternalInterface` 而无 JS 桥,应同时传 `--dummy-external-interface`:
   `available` 为 true,`window.location.href` 等 location 查询返回 `--referer` 的页面
   地址(依次回退为 --spoof-url、实际 SWF URL),其余方法仅 warn 方法名并返回
   undefined,不会抛 Error #2067;不要用 `--spoof-url <页面地址>` 代替该开关。开启
   `RUFFLE_LOG_HTTP` 后,location 回显与每次 HTTP 请求的成功/失败都会打脱敏日志
   (仅方法名、状态码与无查询串的 URL)。

   Cookie 二选一传入(优先级:CLI `--cookie` > 环境变量 `RUFFLE_HOST_COOKIE`):

   ```text
   ruffle_desktop.exe <swf-url> --cookie "name1=value1; name2=value2" …
   ```

   ```powershell
   $env:RUFFLE_HOST_COOKIE = "name1=value1; name2=value2"   # 仅宿主进程环境,切勿落日志
   ```

4. 网络收紧的推荐组合:`--tcp-connections deny` 只拒绝白名单外地址,
   `--socket-allow <host:port>` 命中的地址**直接放行**(优先于 deny 与 ask 弹窗);
   HTTP 资源可另配 `--proxy <proxy-url>` 或依赖系统/环境代理变量;
5. 可选:补丁 SWF——若目标内容需要本地修正版播放文件,用模式 A 的本地文件
   启动方式加载补丁 SWF,再叠加本节的 `--spoof-url <线上SWF的URL>`/`--base`/`--referer`/`-P`/
   `RUFFLE_HOST_COOKIE` 参数,使相对资源与会话仍指向在线源。

## 4. 宿主嵌入与 IPC 协议（完整）

### 4.1 启用嵌入

宿主先创建子视口窗口(如 STATIC 控件),以其 HWND(十进制)设置
`RUFFLE_HOST_PARENT_HWND` 后启动播放器。引擎以 IsWindow 校验句柄:
无效时以 `Invalid or unavailable host parent window` 退出,启动阶段失效时以
`Host parent window became invalid during startup` 报告。未设置该变量时为
普通独立窗口。

回执消息发送给视口的父窗口(GetParent,失败回退视口本身),回执 wParam 携带
播放器进程 PID,宿主据此映射会话。

### 4.2 Windows 消息(WM_APP = 0x8000)

| 消息 | 值 | 方向 | 参数 |
| --- | --- | --- | --- |
| WM_HOST_RESIZE | WM_APP + 0x431 (0x8431) | 宿主 -> 引擎 | wParam = 宽度(1..65535),lParam = 高度(1..65535) |
| WM_HOST_CAPTURE_REGION | WM_APP + 0x432 (0x8432) | 宿主 -> 引擎 | 无参数;路径与区域读环境变量 |
| WM_HOST_CAPTURE_DONE | WM_APP + 0x433 (0x8433) | 引擎 -> 宿主 | wParam = PID,lParam = 1 成功 / 0 失败 |
| WM_HOST_SET_BACKGROUND | WM_APP + 0x434 (0x8434) | 宿主 -> 引擎 | wParam != 0 后台 / == 0 前台 |
| WM_HOST_BACKGROUND_APPLIED | WM_APP + 0x435 (0x8435) | 引擎 -> 宿主 | wParam = PID,lParam = 1 后台 / 0 前台 |

后台模式:正常速率继续离屏渲染,只抑制 swapchain present;重复发送同一状态
不重复触发副作用,但始终回执当前生效状态。

### 4.3 区域截屏

宿主发送 `WM_HOST_CAPTURE_REGION` 后引擎读取 `RUFFLE_HOST_CAPTURE_PATH`
(非空路径)与 `RUFFLE_HOST_CAPTURE_RECT`:

- 未设置 / 空 / `full`:整个视口;
- `px:<x>,<y>,<w>,<h>`:表面像素坐标,w/h 大于 0,钳制到表面,钳制后为空失败;
- `<ref_w>,<ref_h>,<x>,<y>,<w>,<h>`:参考舞台坐标,按 round(高度×值/ref_h) 缩放
  后钳制,钳制后任一维为 0 失败;格式非法记日志并失败回执(lParam = 0)。

截图文件二进制格式:`u32 LE 宽 + u32 LE 高 + RGBA8 像素(行主序,长度 w*h*4)`,
临时文件 + 重命名原子落盘,完成后发 `WM_HOST_CAPTURE_DONE`。

### 4.4 Cookie、弹窗标题与崩溃日志

- Cookie 优先级:CLI `--cookie` > 环境变量 `RUFFLE_HOST_COOKIE`(trim 非空);
  desktop 侧在构造启动选项时解析,绝不输出到任何日志,也不进入 clap Opt;
- Cookie 支持三种标准格式(绝不落日志):
  - 裸 `Cookie` 头多对(`a=1; b=2`):逐项写入并锚定 origin 根路径 `/`,
    对整个源站任意路径发送,不再被困在电影所在目录下;
  - 单行 `Set-Cookie`(含 Domain/Path/Expires/Max-Age/HttpOnly/Secure/SameSite):
    按其 Domain 锚定存储,保留域作用域(父域跨子域、子域仅自身)与 Secure 限制;
  - 多行 `Set-Cookie`(换行分隔,可带 `Set-Cookie:` 前缀):逐行同样处理。
  载入后仅以 info 记录两枚整数计数(loaded/skipped),不落任何 Cookie 内容。
- `RUFFLE_HOST_TITLE`:对话框标题,trim 非空生效,否则默认 `Ruffle`;
- `[ruffle-host-panic]`:嵌入模式未捕获 panic 的单行记录(pid、UTC/本地时间、
  位置、消息),写入 `RUFFLE_HOST_PANIC_LOG` 或 stderr,进程以 101 退出。

## 5. 全部 RUFFLE_* 环境变量（23 个）

| 变量 | 用途 | 默认/备注 |
| --- | --- | --- |
| RUFFLE_HOST_PARENT_HWND | 宿主父视口 HWND(十进制),启用嵌入 | 未设置 = 独立窗口 |
| RUFFLE_HOST_PANIC_LOG | 崩溃记录输出文件 | 未设置时写 stderr |
| RUFFLE_HOST_CAPTURE_PATH | 区域截屏输出路径 | 截屏时必填且非空 |
| RUFFLE_HOST_CAPTURE_RECT | 截屏区域规格(见 4.3) | 未设置/空/full = 全屏 |
| RUFFLE_HOST_TITLE | 对话框标题 | 未设置/空白 = Ruffle |
| RUFFLE_HOST_COOKIE | 登录会话 Cookie 兜底(多对以分号分隔) | CLI --cookie 优先;绝不落日志 |
| RUFFLE_HOST_USER_AGENT | 覆盖默认 User-Agent | trim 非空生效;未设置保持默认 `Ruffle/<版本> (https://ruffle.rs)` |
| RUFFLE_LOG_HTTP | HTTP 脱敏诊断开关(1/true) | 开启后成功请求也打 info;失败/非 2xx 始终 warn;仅方法、状态码与无查询串 URL |
| RUFFLE_HOST_OBJECT_ID | ExternalInterface.objectID 返回值 | trim 非空生效;配合 --dummy-external-interface;未设置时 objectID 为 null |
| RUFFLE_HOST_EI_DEFAULT | dummy EI 未知调用的回退值(empty) | 设为 empty 时未知方法返回空字符串而非 undefined;其余保持 undefined |
| RUFFLE_AVM2_PROFILE | 启用 AVM2 逐帧剖析 | 默认关闭 |
| RUFFLE_AVM2_PROFILE_FRAMES | 剖析保留帧数 | 仅剖析开启时有效 |
| RUFFLE_BITMAP_BUDGET_MB | CPU 位图预算,单位 MB | 代码默认 192 |
| RUFFLE_COLD_RESOURCE_FRAMES | 冷资源驻留帧数 | 代码默认 1800 |
| RUFFLE_EVICT_CPU_BITMAPS | 是否逐出 CPU 位图;0 = 关闭 | 非 0/未设置 = 开启 |
| RUFFLE_GC_BUDGET_MS | 每帧增量 GC 毫秒预算 | 未设置走默认预算 |
| RUFFLE_GPU_REPORT | 周期性 wgpu 内存报告开关(1/true) | 默认关闭 |
| RUFFLE_GRAPHICS_STRICT | 严格图形后端探测(1/true) | 默认自动探测 |
| RUFFLE_HEAP_STATS | 启用跟踪分配器堆统计 | 默认关闭(测试除外) |
| RUFFLE_MAX_LOG_BYTES | 日志轮转上限,单位字节 | 代码默认 16 MiB |
| RUFFLE_SOCKET_BUDGET_MS | Socket 单帧时间预算,单位毫秒 | 未设置走默认预算 |
| RUFFLE_SOCKET_MAX_ACTIONS | Socket 单帧动作数上限 | 未设置走默认上限 |
| RUFFLE_WGPU_BLOCK_MIB | wgpu 内存块大小覆盖,单位 MiB | 未设置 = 自动 |

## 6. 构建复用与 provenance.json 校验规范

统一入口:`scripts/build-desktop.ps1 -Profile <debug|release> [-Target <triple>]
[-Offline] [-OutputDir <dir>] [-OutputExe <path>] [-CheckReuse] [-Force]`。
桌面构建固定 `cargo build --locked --package ruffle_desktop --bin ruffle_desktop
--target x86_64-pc-windows-msvc`,与共享缓存的
`$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/<profile>/` 对齐。

复用规则(零重编):除非 `-Force`,脚本先核对输出目录既有 `provenance.json`
签名与当前配方一致(recipe_commit、rustc_version、runtime_sha256、source_dirty
四项全部相等,且既有 exe 的 SHA256 仍等于记录值)才直接复用退出;
签名不一致则正常增量构建。`-CheckReuse` 显式表达'先验签再决定'意图。

产物旁的 `provenance.json` 标准字段:`product`、`version`、`profile`、
`target`、`offline`、`recipe_commit`(构建时 HEAD)、`source_dirty`、
`cargo_lock_sha256`、`rustc_version`、`runtime_sha256`(exe 的 SHA256)、
`built_at_utc`、`executable`。独立校验方法:

```powershell
$prov = Get-Content .\provenance.json -Raw | ConvertFrom-Json
(Get-FileHash .\ruffle_desktop.exe -Algorithm SHA256).Hash -eq $prov.runtime_sha256
(Get-FileHash <引擎根>/Cargo.lock -Algorithm SHA256).Hash -eq $prov.cargo_lock_sha256
git -C <引擎根> rev-parse HEAD   # 应等于 $prov.recipe_commit 且 $prov.source_dirty 为 false 的干净构建
```

测试入口:`scripts/test-engine.ps1 [-Core] [-Wgpu] [-FrontendUtils] [-Desktop] [-All]`,
内部为宿主目标的 `cargo test --offline --locked`,复用共享 dev/test 缓存。

## 7. 复制到任意新游戏仓的通用接入规范模板

将下面整段贴入新游戏项目仓根目录的 AGENTS.md(替换尖括号占位项),
新对话即可自动发现共享缓存并按统一入口构建,无需在本手册另行说明:

```markdown
## 引擎接入（通用，勿改协议）

- 引擎仓通过环境变量 `RUFFLE_ENGINE_ROOT` 定位,未设置时依次尝试同级目录
  `../new-ruffle`;接入前先运行引擎的 `scripts/import-env.ps1 -Check`
  核对共享缓存(`RUFFLE_ENGINE_ROOT`/`RUSTUP_HOME`/`CARGO_HOME`/`CARGO_TARGET_DIR`)。
- 构建/测试只经引擎脚本:`<引擎根>/scripts/build-desktop.ps1` 与
  `<引擎根>/scripts/test-engine.ps1`;严禁在本仓新建平行 `target/` 或绕过脚本构建。
- 本项目差异(游戏地址、参数、Cookie、白名单)只写在本仓配置与启动脚本中,
  通过命令行参数与 `RUFFLE_HOST_*` 环境变量注入引擎;引擎仓保持零特化,
  禁止把本项目专属名称/地址/坐标写入引擎仓。
- 嵌入启动参数示例(按需增删;直连远端 SWF 时不传 --spoof-url,页面地址走 --referer):`--base <基准地址>`
  ``--referer <页面地址> -P<flashvar>=<值> --tcp-connections deny
  --socket-allow <主机:端口>`;Cookie 经 `--cookie` 或环境变量
  `RUFFLE_HOST_COOKIE` 注入(绝不落日志)。协议细节见引擎仓 docs/INTEGRATION.md。
```

## 8. 故障排查速记

- 缓存未命中/重复下载:先跑 `import-env.ps1 -Check`,确认四项变量指向共享源;
- 复用未生效:比对 provenance 的 recipe_commit/rustc_version/runtime_sha256/
  source_dirty 与当前值,任一不一致即会触发增量重编(属预期);
- Cookie 未携带:确认 CLI `--cookie` 与 `RUFFLE_HOST_COOKIE` 至少其一非空,
  多对 Cookie 以 `; ` 分隔;凭据值切勿打印到日志排查,仅核对是否已设置;
- socket 被拒:白名单按精确 `host:port` 字符串匹配,注意宿主与端口写法一致。
