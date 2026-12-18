# RAM Atlas

RAM Atlas 是一款用 Rust 和 GPUI Kit 编写的 Windows 内存分析工具。你可以从一段内存上涨的曲线出发，比较各个进程的工作集变化，追踪文件映射，再把现场保存成快照供离线分析。

> [**ram-atlas**](https://github.com/naixue2233/ram-atlas) 目前还在早期开发阶段。欢迎通过 [Issues](https://github.com/naixue2233/ram-atlas/issues) 反馈问题或提出建议，也欢迎提交 [PR](https://github.com/naixue2233/ram-atlas/pulls) 一起改进项目！

**Windows 10 / 11 x64** · [快速开始](#快速开始) · [排查内存增长](#排查内存增长) · [定时清理](#定时清理) · [构建与测试](#构建与测试)

![内存概览，展示两分钟内的物理内存趋势、页面分布、提交量和进程工作集排行](docs/images/overview.png)

*界面截图使用示例数据。*　[进程表 · 浅色](docs/images/process.png)　[进程表 · 深色](docs/images/dark.png)　[迷你窗口](docs/images/mini.png)　[清理设置](docs/images/timer.png)

## 快速开始

已有可执行文件时，双击 `RAM-Atlas-GPUI.exe` 即可运行。使用仓库源码时，请先按[构建与测试](#构建与测试)生成 `ramatlas.exe`。程序无需安装驱动或后台服务。

- **日常监控**可直接使用普通权限。打开「内存概览」查看最近两分钟的走势，或将窗口切换为迷你模式并置顶。
- **完整物理页扫描和系统清理**通常需要管理员权限。遇到权限提示时，可退出后右键选择「以管理员身份运行」。程序不会自动提权。
- **采样间隔**可在左下角「设置」中调整。物理页和文件映射在首次进入对应视图时扫描，之后按 `F5` 更新。对照不同视图时，请留意状态栏的采集时间。

## 排查内存增长

例如，打开一个大型项目后，系统可用内存减少了 2 GiB。要找出哪些进程在这段时间内增加了占用，可以这样做。

1. 在打开项目前进入「进程」，点击 **设置基线**，记录此刻各进程的工作集。
2. 打开项目，等内存曲线趋于稳定，再点击 **工作集变化** 列，按增量从大到小排序。
3. 用进程名或 PID 筛选，双击目标行，对照工作集、私有工作集和私有提交。若怀疑与某个文件有关，在「文件汇总」中搜索文件名，双击进入「映射明细」查看关联进程。
4. 按 `Ctrl+S` 保存快照，或按 `Ctrl+E` 导出当前筛选结果。

基线用 PID 和创建时间识别同一进程。变化列显示「—」时，表示基线中找不到匹配项。**基线之后才启动的进程**也会显示「—」，可按「工作集」列查看这些进程当前的占用。

<details>
<summary>展开查看进程表和实时曲线</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark.png">
  <img alt="进程表按工作集排序，顶部显示物理内存、系统提交、缓存、备用内存和内核池曲线" src="docs/images/process.png">
</picture>

</details>

### 如何读懂数据

| 视图 | 可以看到什么 | 解读时注意 |
| --- | --- | --- |
| 进程、内存概览 | 工作集、提交量、内核池和实时趋势 | 进程页的五条曲线独立缩放。系统提交百分比以提交上限为分母，其余以物理内存总量为分母。 |
| 备用优先级 | P0 至 P7 各级备用页的大小和占比 | 备用页已计入可用内存。系统缓存与备用内存有重叠，两项不能直接相加。 |
| 用途统计、物理页、物理范围 | 页面用途、状态和物理地址 | 双击范围可跳转到起始页，也可输入十六进制地址定位。每批 512 页，逐页扫描上限为 1 TiB。 |
| 文件汇总、映射明细 | 可访问进程的文件映射和驻留量 | 共享页可能重复计入。统计不含未映射的系统文件缓存，也无法逐页确定物理内存所属的文件。 |

物理页扫描只读取页框元数据。Windows 版本或权限限制完整扫描时，程序会尝试显示仍可读取的物理范围。

## 快照与导出

| 快捷键 | 操作 |
| --- | --- |
| `Ctrl+F` | 搜索当前表格 |
| `F5` | 刷新当前视图或重新扫描 |
| `Ctrl+S` | 保存系统样本、趋势和已完成的扫描到 `.ratlas` 快照 |
| `Ctrl+O` | 打开只读快照，也可将快照拖入窗口 |
| `Ctrl+E` | 按当前排序和筛选结果导出 CSV，容量以字节为单位，物理页仅导出当前批次 |
| `Esc` | 返回上一步或关闭对话框 |

如需把文件映射或物理页带入快照，请先进入对应视图并等扫描完成。离线模式下清理功能会停用，点击「返回实时」可恢复监控。`.ratlas` 是 RAM Atlas 的独立格式，与 Sysinternals RAMMap 的 `.rmp` 不兼容。

> [!NOTE]
> 快照、CSV 和截图可能包含进程名、PID 和本机文件路径。提交问题或分享排查结果前，请先检查这些信息。

## 定时清理

**默认关闭，仅在当前运行期间有效。** 只想执行一次时，从右上角「内存清理」进入，选择项目并确认即可。

1. 打开左下角「定时清理」，输入 **1 至 1440 分钟**的整数间隔。
2. 选择缩减进程工作集、写回已修改页面、清空全部备用列表，或仅清空优先级 0 的备用列表。两种备用列表选项互斥。
3. 点击「下一步」查看影响，确认后点击「启用定时清理」。首次执行会等待一个完整间隔。
4. 点击状态栏倒计时，可查看上次结果、调整任务或选择「停止定时」。

暂停采样、最小化或隐藏到托盘时，定时任务仍会运行。后台扫描或保存任务繁忙时会跳过本轮。退出程序、成功打开快照或清理失败时，定时任务会停止。

> [!WARNING]
> 清理会影响整个系统。缩减工作集可能引起短时卡顿，写回页面会增加磁盘写入，清空备用列表可能使应用下次访问文件时变慢。Windows 可以直接复用备用页，通常无需定期清空。

## 构建与测试

在 Windows x64 上安装 Git、Rustup、Visual Studio C++ Build Tools 和 Windows SDK。项目通过 [rust-toolchain.toml](rust-toolchain.toml) 指定 Rust 1.100.0，使用 MSVC 工具链。

```powershell
git clone https://github.com/naixue2233/ram-atlas.git
Set-Location ram-atlas
cargo build --release --locked
.\target\release\ramatlas.exe
```

运行常规测试，再用 `--check` 在隐藏窗口中验证首帧绘制和只读采样。退出码为 `0` 表示启动检查通过。

```powershell
cargo test --release --locked
$app = Start-Process -FilePath .\target\release\ramatlas.exe -ArgumentList '--check' -Wait -PassThru -WindowStyle Hidden
$app.ExitCode
```

<details>
<summary>实机扫描测试与界面预览</summary>

具备物理页分析权限时，可额外验证逐页扫描、文件映射、快照回读和八个视图的 CSV 导出。定时任务测试使用模拟回调，不会执行系统清理。

```powershell
cargo test --release --locked -- --include-ignored
```

以下命令会将**本机实时数据**渲染到 `preview/` 下的 PNG 文件。该目录已加入 [.gitignore](.gitignore)。

```powershell
$env:ATLAS_PREVIEW = 'preview'
cargo run --locked --features preview
Remove-Item Env:ATLAS_PREVIEW
```

</details>

## 设计参考与致谢

内存分析视图参考 [RAMMap](https://learn.microsoft.com/en-us/sysinternals/downloads/rammap)，清理选项参考 [Mem Reduct](https://github.com/henrypp/memreduct)。界面借鉴 [Argus](https://github.com/Ray-lea/Argus) 的布局，使用 [GPUI Kit](https://gpui-kit.com) 绘制表格和图表，通过 Windows API 获取内存数据并管理系统托盘。
