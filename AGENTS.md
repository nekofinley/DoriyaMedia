# Agent 工作规则

项目背景与任务卡见 `docs/android-windows-client-plan.md`（§0 进度、§14 执行规则）和 `README.md`。

## 磁盘与临时文件（必须遵守）

这台机器磁盘紧张。过去的 agent 留下过 40+ 个 `.tmp-*` WebView 配置目录、12 GB 的 Tauri `target/`、
4.5 GB 的 `%TEMP%\doriya-audit-target`，以及 7 GB 的 HLS 缓存，把磁盘写满过。

1. **临时文件只放在 `.tmp/<任务名>/` 下**（已被 gitignore，清理脚本会删）。不要在仓库根目录、
   `clients/windows/` 或 `src-tauri/` 下直接写 `*.log`、`*.out`、`*.err`、`*.png`、`*.tmp`。
2. **不要每跑一次就新建一个带随机后缀的目录**（如 `.tmp-wv2-<guid>`、`localappdata-xxx`）。复用一个固定路径，
   用完即删。WebView2/Edge/Chrome 的 `--user-data-dir` 和 `WEBVIEW2_USER_DATA_FOLDER` 指向
   `.tmp/profiles/<名字>`，探针结束后立即删除。
3. **不要另开 cargo target 目录**：不要把 `CARGO_TARGET_DIR` 设到 `%TEMP%` 或其他新位置，复用
   `clients/windows/src-tauri/target`。除非任务卡要求，不要跑 `--release` / `tauri build`（非 debug）。
4. **不要把运行时、安装包、zip 下载/解压进仓库**（例如 WebView2 固定版 runtime、Edge 副本）。确实需要的话放在
   `.tmp/`，并在结束时删除。
5. 不要把 `data/cache/hls` 当成测试临时目录；E2E 用脚本自带的临时 data 目录。
6. **开始工作前**：如果 C 盘可用空间低于 15 GB，先运行清理脚本再构建。
7. **每次任务结束、写最终报告之前**必须执行：

   ```powershell
   .\scripts\clean-workspace.ps1          # 删除临时文件和构建输出
   git status --short                     # 只应剩下本次有意修改的源码
   ```

   在最终报告里写上释放了多少空间。清理脚本绝不会碰被 git 跟踪的文件、`config.json`、`data/*.db`、
   `internal/web/dist`。如果后续步骤马上还要用到构建产物，可以加 `-KeepBuild`，但仍须清理临时文件。
   需要更彻底时：`-IncludeDeps`（node_modules / NuGet 包）、`-IncludeHlsCache`（`data/cache/hls`）。
   不确定会删什么时先跑 `-DryRun`。
8. 新增会写文件的脚本或探针时，输出路径必须落在第 1 条规定的位置；如果引入新的产物目录，要同时加入
   `.gitignore` 和 `scripts/clean-workspace.ps1`。
