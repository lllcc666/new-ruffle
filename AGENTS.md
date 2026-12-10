# AGENTS.md — 任意新对话在本仓工作的 10 秒冷启动规范

本仓库是完全通用的定制 Ruffle v0.8.0 桌面引擎底座:不绑定任何具体游戏,
可被任意项目(本地 SWF 客户端、在线页游桌面客户端)以子窗口嵌入方式接入。
完整接入手册见 docs/INTEGRATION.md。

## 1. 本机共享编译缓存发现协议（强制，先于一切构建）

本工作站只有一个共享 Rust 缓存源(工具链、crate 注册表缓存、增量目标目录),
所有接入项目共用同一份编译产物。任何新对话在构建/测试前必须先发现它:

1. 检查当前环境是否已带缓存变量(调用方已设置的变量优先级最高,禁止覆盖):
   `$env:RUSTUP_HOME`、`$env:CARGO_HOME`、`$env:CARGO_TARGET_DIR`。
2. 一秒确认:运行 `pwsh -NoProfile -File scripts/import-env.ps1 -Check`,
   核对 `RUFFLE_ENGINE_ROOT`、`RUSTUP_HOME`、`CARGO_HOME`、
   `CARGO_TARGET_DIR`、`rustc --version` 输出。
3. 未带变量时,先 dot-source `scripts/import-env.ps1`:它会自动导入仓库根的
   未入库文件 `.ruffle-local-env.ps1`(若存在;该文件只补全未设置的变量),
   并在未设置时把 `RUFFLE_ENGINE_ROOT` 置为本仓库根。
   模板见 `.ruffle-local-env.example.ps1`;从其他项目仓接入时,先定位引擎根
   (环境变量 `RUFFLE_ENGINE_ROOT`,或同级目录 `../new-ruffle`),再 dot-source
   `<引擎根>/scripts/import-env.ps1`。
4. 统一构建入口(禁止绕开):`scripts/build-desktop.ps1`(桌面程序),
   统一测试入口:`scripts/test-engine.ps1`。两者都自动导入上述环境,
   并固定离线锁定构建:`cargo build/test --offline --locked`,桌面构建附带
   `--target x86_64-pc-windows-msvc`,使产物对齐共享缓存中的
   `$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/<profile>/`,registry 依赖零重编。
5. 红线:严禁在任何消费项目新建平行的 `target/` 目录、严禁改用默认空缓存、
   严禁联网重复下载已缓存 crate。缓存未命中先查第 2 步输出,而不是另起炉灶。

## 2. 零特化红线（引擎仓纯净度）

- 本仓库(引擎仓)禁止写入任何具体游戏的名称、URL、SWF 文件、屏幕坐标、
  私有协议字段或账号/凭据样例;已跟踪文件做大小写不敏感扫描时,
  游戏专属词必须 0 命中。
- 一切项目差异只能通过既有通用接口表达:命令行参数、环境变量、
  宿主消息协议(见 docs/INTEGRATION.md),以及消费项目自己仓库中的配置。
- `RUFFLE_HOST_COOKIE` 等凭据类环境变量只经环境传递,**绝不写入任何日志**,
  也不得进入 clap 的 `Opt` 结构体或被 Debug 输出。

## 3. 常用命令速查

```powershell
# 缓存一秒确认
pwsh -NoProfile -File scripts/import-env.ps1 -Check
# 增量/release 构建(签名命中时零重编复用,见 INTEGRATION 的 provenance 规范)
.\scripts\build-desktop.ps1 -Profile release -Offline
.\scripts\build-desktop.ps1 -Profile release -Offline -CheckReuse
# 单元测试(-Core/-Wgpu/-FrontendUtils/-Desktop/-All)
.\scripts\test-engine.ps1 -FrontendUtils -Desktop
```

## 4. 跨项目接入入口

- 模式 A(本地 SWF 桌面客户端)与模式 B(在线网页 Flash 游戏桌面客户端,
  WebView2 登录交接)的完整步骤、IPC 协议、23 个环境变量表、构建复用与
  provenance 校验、以及可直接复制到任意游戏仓的接入规范模板:
  见 docs/INTEGRATION.md。
- 引擎功能与参数总览见 README.md。

## 5. 提交纪律

- 构建与测试全绿后再提交;提交前对**将被跟踪**的文件(排除本机环境文件)
  做零特化扫描,确认干净。
- 本机专用文件 `.ruffle-local-env.ps1` 已被 `.gitignore` 忽略,永不入库、
  永不暂存;模板使用 `.ruffle-local-env.example.ps1`(仅占位路径)。
