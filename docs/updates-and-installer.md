# YukiLume 更新、安装和开机自启迁移

## 使用

进入「设置 → 设置与关于 → 软件更新」。可随时点「检测更新」，也可以关闭启动检查。启动时默认延迟 12 秒请求一次，手动检查会取消当次待执行的启动检查。检查过程中禁止重入。旧配置没有这个开关时采用默认值，导入配置保留本机选择。

| 场景 | 行为 |
| --- | --- |
| 发现较新的正式版 | 显示当前版本、新版本、当地发布时间和可滚动的更新摘要。主窗口未激活、收在托盘、其他弹窗或交互占用时等待。 |
| 立即更新 | 默认浏览器打开该版本的 GitHub 发布页。自行选择安装版或便携包，确认文件及校验值，退出托盘中的旧版后运行安装程序或解压覆盖。浏览器启动失败可复制链接。 |
| 稍后再说或 Esc | 同一正式版本 24 小时内不再自动弹窗。更高版本、手动检测和设置里的「查看更新」均可提前查看。 |
| 版本相同或本地更高 | 自动检查不发通知。手动检查在设置卡片显示比较结果。 |
| 无网络、限流、证书错误、超时、响应异常 | 自动检查静默结束，不连续重试。手动检查允许重试或查看项目发布页。 |

### 关键实现

- [src/update.rs](../src/update.rs) 用独立线程和系统 WinHTTP 访问 `https://api.github.com/repos/naixue2233/YukiLume/releases/latest`。请求使用系统代理和证书验证，禁用重定向、身份认证和 Cookie。不读取 gh 凭据，不发送内存样本、路径、进程列表或偏好文件。DNS、连接、发送、读取分别设为 4、4、4、6 秒。UI 等待上限 20 秒，迟到的结果丢弃。正文上限 512 KiB。
- 从 Cargo 取得当前版本。只解析可选 `v` 或 `V` 加完整 SemVer 的正式标签，拒绝草稿、预发布标记、带预发布后缀的标签和无效响应。`cmp_precedence` 按版本优先级比较，忽略构建元数据。`0.10.0` 高于 `0.9.9`，`0.4.1` 高于 `0.4.1-dev`。同一版本的不同构建不会重复提示。
- `published_at` 按 RFC 3339 解析并显示为本地时间，异常时标明暂无时间。`body` 提取为最多 1200 个字符的纯文本，没有正文时引导用户查看发布页。只使用固定仓库和通过校验的版本标签拼接地址，不执行正文中的代码或打开其中的链接。
- [src/actions.rs](../src/actions.rs) 通过原有 UI 定时器非阻塞轮询。窗口就绪后只消费一次待显示状态。[src/modal.rs](../src/modal.rs) 和 [src/shell.rs](../src/shell.rs) 处理弹窗、按钮和 Esc。[src/settings.rs](../src/settings.rs) 和 [src/prefs.rs](../src/prefs.rs) 保存开关并提供手动检查。
- 提示出现和选择稍后时，在配置目录原子写入 `update-reminder.json`，只记录归一化版本号和毫秒时间戳。默认位于 `%LOCALAPPDATA%\RAM Atlas`。记录损坏、不可写或系统时间回拨时，后续启动可能再次提示，不会阻止应用运行。此记录不随配置导入或导出。

```rust
// src/update.rs 中的关键判断，省略了版本解析和错误处理
let newer = remote.cmp_precedence(&local) == std::cmp::Ordering::Greater;
let show = newer && visible && (manual || !snoozed(path, &version, now));
```

## 已启用的登录启动项如何迁移

[入口](../src/main.rs) 在正常启动和登录启动时先检查旧项，再执行原有单实例判断。安装程序复制成功后调用 `YukiLume.exe --migrate-startup`，仅执行迁移并退出。失败返回 3，安装仍可用。普通启动将在下次重试。调试构建、`--check`、截图预览和设置了 `ATLAS_CONFIG_DIR` 的隔离运行不执行自动迁移。

1. [src/login/migrate.rs](../src/login/migrate.rs) 仅读取当前用户的 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 和 Windows 已知文件夹 `FOLDERID_Startup`。不操作 HKLM、公共启动目录、计划任务或其他用户。普通用户需有该注册表项的查询、写入权限，以及旧快捷方式的读取和删除权限。遇到组策略限制时不提权。
2. 识别 `RAM Atlas`、`YukiLume`、`RAM-Atlas-GPUI`、`RAMAtlas`、`RAM Atlas GPUI` 以及对应的 `.lnk`。通过 Shell Link COM 接口只读目标和参数，不解析脚本或执行旧程序。仅接受约定的启动参数和无额外参数的明确路径。保留 Windows 启动应用已禁用的别名或快捷方式，不修改 `StartupApproved`。
3. 本地文件存在时，读取 PE 的产品名和产品版本。旧版可迁移，较新的程序受保护。相同版本且旧文件仍在时，仅明确安装可切换路径，避免两个便携副本互相改写。旧文件已删除时仅接受已知程序文件名。临时解压目录、网络位置、非固定磁盘和非标准新文件名不作为自动迁移目的地。先把便携版移到固定目录，再启动。
4. 以原 `RAM Atlas` 的模式为准，其次为已识别别名、快捷方式。`--hidden` 保持托盘，`--login` 或无参数保持主窗口。没有可迁移的已启用入口时不主动开启自启。保留原值名以延续系统对该名称的启动选择。只有命令发生变化或需要清理时才写入。
5. [src/login.rs](../src/login.rs) 构造带双引号的绝对路径，含参数不得超过 260 个 UTF-16 单元。替换前再次核对原注册值。新命令写入并回读成功后，逐个比对旧值和快捷方式内容再移除，最后再次核验。清理失败时尝试恢复已删除的项，再恢复旧值。发现并发更改时保留外部修改。部分恢复失败时尽量保留可用的新入口，并在「启动与后台」显示提示。注册表与文件操作不具备跨介质事务保证。
6. 无法确认的同名项、异常参数和访问受限的目标会保留。若迁移未完成，检查「设置 → 启动与后台」的路径、Windows 启动应用和 `shell:startup`。先确认旧程序归属，再选择「改用当前路径」。不删除旧程序、用户数据或其他软件的启动项。

```rust
// src/login/migrate.rs 的 apply 函数采用以下写入顺序
if value(root, RUN, NAME)? != original {
    return Err(CONFLICT.into());
}
run.set_value(NAME, &cmd).map_err(registry_error)?;
verify()?; // 确认新入口后才处理旧别名和快捷方式
```

## 构建安装包

在 Windows x64 使用仓库的 Rust 工具链、MSVC、Windows SDK、PowerShell 7 和 Inno Setup。已使用 Inno Setup 7.1.1 验证。安装了简体中文语言文件时自动加入中文向导。

```powershell
cargo test --locked
.\scripts\package.ps1
# 也可明确指定编译器，依赖已缓存时使用离线构建
.\scripts\package.ps1 -Offline -Iscc "$env:ProgramFiles\Inno Setup 7\ISCC.exe"
```

- [scripts/package.ps1](../scripts/package.ps1) 从 Cargo 元数据读取版本，用 `cargo build --locked --release` 获取实际 EXE 和由 `build.rs` 生成的图标。核对 PE 产品版本和 x64 架构并运行 `--check`。`dist` 中生成独立 EXE、`YukiLume-<版本>-win-x64.zip`、`YukiLume-<版本>-setup-x64.exe` 与 `SHA256SUMS.txt`。ZIP 仅收录程序、许可证、第三方声明和说明文档。依赖版本改变时同步复核 `THIRD-PARTY-NOTICES.txt`。
- [installer/YukiLume.iss](../installer/YukiLume.iss) 固定 `AppId`，`PrivilegesRequired=lowest`，默认目录 `%LOCALAPPDATA%\Programs\YukiLume`，支持 Windows 10/11 x64。复用安装目录，创建开始菜单入口，桌面快捷方式和安装后运行均可选。文件被占用时要求从托盘退出。卸载只移除指向安装目录内该 EXE 且参数完全匹配的主启动项，保留配置、快照及用户文件。
- 版本来自 [Cargo.toml](../Cargo.toml)。正式发布前去掉 `-dev`，同步 `Cargo.lock` 和变更日志，重新打包，确认安装器与 ZIP 的 SHA-256。当前脚本不签名。若另行签名，需在打包前签署程序，包生成后签署安装程序，再重新生成校验清单。发布时使用匹配的正式标签和发布说明，将该 Release 设为 Latest。开发包不应覆盖正式版附件。

## 回归验证

1. `cargo test --locked` 覆盖版本判断、异常响应、提示冷却、旧设置兼容、隔离的 HKCU 子键和临时快捷方式、锁定回退、禁用保护、原有采样与托盘测试。网络测试和需要额外 EXE 的测试默认跳过。
2. `cargo test --release --locked update::tests::live_github -- --ignored --nocapture` 可验证真实接口。遇到匿名限流时，用下面的命令重放官方响应。它只验证数据解析和比较，网络错误路径需单独测试。
3. 在隔离用户或虚拟机中使用较旧的正式版本检查更新，确认弹窗字段、立即更新的目标页、Esc 和稍后再说。关闭后重启应静默，手动检查仍可查看。断网时启动不应出现错误对话框。
4. 在测试账户分别准备关闭、旧路径、重复项、已禁用、文件被锁定和第三方同名项。升级后检查 `Run`、`shell:startup`，再注销登录验证实际启动次数及窗口模式。卸载前将启动目标改为另一副本，确认卸载不会清除它。
5. 检查安装版和 ZIP 版均能执行 `--check`，覆盖升级后核对程序哈希，卸载后保留用户文件。用 [src/preview.rs](../src/preview.rs) 生成模拟更新弹窗和迷你窗口截图。

```powershell
$env:YUKILUME_RELEASE_FIXTURE = Join-Path $env:TEMP 'yukilume-release.json'
gh api repos/naixue2233/YukiLume/releases/latest | Set-Content -Encoding utf8NoBOM $env:YUKILUME_RELEASE_FIXTURE
cargo test --release --locked update::tests::live_github -- --ignored --nocapture
Remove-Item Env:YUKILUME_RELEASE_FIXTURE

# 将变量指向实际存在的旧版和本次构建
$env:YUKILUME_LEGACY_FIXTURE = (Resolve-Path .\old\YukiLume.exe).Path
$env:YUKILUME_CURRENT_FIXTURE = (Resolve-Path .\target\release\yukilume.exe).Path
cargo test --release --locked login::migrate::tests::real_product_resources_and_no_downgrade -- --ignored
```
