# Toss 验收记录

## 2027-01-02 PDF 渲染移入子进程

[process.rs](src/backend/pdf/process.rs) 用同一个程序另起进程解析和画页，文件经管道传入，子进程不打开任何文件。它给自己设 **2 GiB** 内存上限（[limits.rs](src/platform/limits.rs)：Windows 用 Job Object，Linux 用 `RLIMIT_AS`），打开和每一页各限 **60 秒**。某一页弄垮子进程时只报这一页，翻到其他页会重新启动。Word 的 F5 预览窗口和 `toss info` 的页数也走这条路。

- **坏文件**：破坏测试找到的 10 份坏 PDF 全部重放，都以普通错误结束，主程序内存峰值 11 MB（Linux）。再随机改坏 **5.2 万份**（8 分钟），主程序没有崩溃或卡死，也没有留下子进程。
- **速度**（Windows，7 次取中位数）：普通页每页多 1–3 毫秒；最大的页（4096×4096）39 → 64 毫秒；打开文件多 45–85 毫秒。
- **真窗口**（Windows 发布版）：画面正常；子进程被结束后窗口还在；主程序被强行结束后子进程自行退出。Linux 的窗口没有重新实看。
- **全套检查**：Windows 全功能 **600 通过 / 0 失败 / 7 忽略**、最小构建 **201 / 0 / 4**、`rwml` **289**，发布版 `23,064,064` 字节。Linux WSL 全功能 **602 / 0 / 4**，发布版 `35,769,256` 字节。格式检查和严格 Clippy 通过。
- **局限**：画一页最多让窗口停顿 60 秒。上游 hayro 正在处理其中一部分（#1558、#1301、#2244，截至当天未合并）。

## 2027-01-02 破坏测试短跑（Linux WSL）

测试程序把样本随机改坏，再交给 Toss 正式的处理代码，看会不会崩溃、卡死、超内存或把文件写到目录外。它只存在于源码副本中，不进发布版。编译时开着整数溢出检查和 debug 断言，FFmpeg 未用汇编。

- **数量**：普通版 13 类共约 **88 万份**（12 分钟）；给 C 代码加 AddressSanitizer 的版本约 **36.9 万份**（12 分钟）。另单跑 DOC 474 万份、PDF 6.5 万份。
- **除 PDF 外**：没有卡死、写出目录、残留临时文件或 C 代码内存越界。
- **DOC**：样式号为 0 时有一次减法溢出（[papx.rs](third_party/rwml/src/papx.rs)）。正式版中结果随即丢弃，没有影响；已改正并加测试，`rwml` **289** 通过。
- **PDF（当天已用子进程隔离，见上一节）**：改坏的 PDF 能让 hayro `0.10.0`（当前最新版）申请数 GB 内存而崩溃，或长时间画不完。已见四类原因：平铺图案的格子大得离谱而间距正常、虚线长度大得离谱（在 kurbo 中）、JPEG 2000 的尺寸或分块数虚报、普通图片尺寸虚报。Toss 现有的页面尺寸上限拦不住。
- **工具自检**：故意埋的 11 种错误都能抓到；其中越界读取只有 AddressSanitizer 版能抓到。
- **未覆盖**：JBIG2、MSIX、带签名的真实 EXE、终端画面、窗口和声音输出，以及 FFmpeg 汇编。含中文的 DOCX 转 PDF 因 WSL 没有中文字体，只测了英文样本。

## 2027-01-02 v0.1.7 之后的小修补

基于 `13a362eb`，未新增第三方 crate。

- **拼接的 `.gz` / `.xz`**（[compressed.rs](src/backend/archive/libarchive/reader/compressed.rs)）：单独的 `.gz`、`.xz` 可以由多段拼接而成，与 `zcat`、`xzcat` 一致。大小上限按合计算，每一段都校验。压缩 TAR 仍只接受一段。
- **显示的路径**（[error.rs](src/core/error.rs)）：解压提示和报错不再带 Windows 的 `\\?\` 前缀，实际读写仍用原路径。
- **打开文件**（[input.rs](src/core/input.rs)）：类型识别、`info`、图片、单独的压缩文件、DOCX 和表格改为不阻塞打开，并核对打开的确是普通文件。普通压缩包由 libarchive、Linux 音视频由 FFmpeg 按路径打开，这两处仍会先检查再打开。`libc` 因此成为 Unix 上的固定依赖。
- **超限的退出码**：DOC、DOCX、EPUB 超过 Toss 的上限时由 6（文件损坏）改为 1，与压缩包和 PDF 一致。
- **依赖公告**（`cargo audit`，2027-01-02）：根锁文件没有漏洞，只有 `ttf-parser` 停止维护的提示。`doxx` 和 `toss-sheet` 自带锁文件里的 `serde_json`、`rustix`、`serde` 已更新，它们只在单独测试子包时使用。
- **全套检查**（Rust `1.101.0`，`all.sh`）：Windows 全功能 **595 通过 / 0 失败 / 7 忽略**、最小构建 **201 / 0 / 4**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**，发布版 `23,011,840` 字节。Linux WSL 全功能 **597 / 0 / 4**、`doxx` **72**、`toss-term-image` **24**，发布版 `35,731,440` 字节。格式检查和严格 Clippy 通过。

## 2027-01-01 修复第二批优化带来的三处回退

独立验收 `ff1d3e0b` 时发现，都由 `49c62c58` 引入，v0.1.6 没有。

- **文本阅读器漏行**（[window.rs](src/backend/text_reader/window.rs)）：往回跳的行数超过窗口高度时，多出的行留在了可见行里，随后读到的内容接错位置。例如 24 行终端里 PgDn、PgDn、Home、PgDn、PgDn，行号 43 显示第 64 行。多出的行现在放进下方缓存。另修一处：整页翻到很长的最后一行再往上滚，该行没显示的部分会成为多余的一行。
- **换行计数**（[scan.rs](src/backend/text_reader/scan.rs)）：换行后紧跟 `0x0B` 时会多算一行，改用不跨字节进位的判断。
- **Windows 目录打包**（[windows.rs](src/platform/archive_fs/directory/windows.rs)、[directory_walk.rs](src/backend/archive/libarchive/directory_walk.rs)）：目录项里的文件大小会过时，含硬链接文件或正被写入的文件时报 `source changed`。撤回 `ArchiveDir::entries()`，恢复从打开的文件读取大小和时间。
- **回归测试**：新增 5 项。4 项文本测试在旧代码上都失败；其中一项用 20 份随机文本、各 120 次按键，与不带缓存的窗口逐行比较。打包测试覆盖硬链接和打开中的文件，旧版失败由发布版程序重现。
- **全套检查**（Rust `1.101.0`，`all.sh`）：Windows 全功能 **592 通过 / 0 失败 / 7 忽略**、最小构建 **200 / 0 / 4**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**，发布版 `23,004,672` 字节。Linux WSL 全功能 **595 / 0 / 4**、`doxx` **72**、`toss-term-image` **24**，发布版 `35,725,640` 字节。格式检查和严格 Clippy 通过。
- 与 v0.1.6 对照 367 项输出，32 项不同，都是 `info` 新字段和 TIFF/ICO 支持。

## 2027-01-01 依赖去重与特性瘦身（`KindProbe` / `WorDF` / `doxx` / `rwml` / `flate2` / `toss-sheet`）

基于 `160beab2`，完成仓内与外部自有仓（`KindProbe` `38140fb6`、`WorDF` `7f0e540f`）依赖去重与冗余特性清理，未引入任何新增 crate：

- **接回 `KindProbe`（`38140fb6`）与 `WorDF`（`7f0e540f`）**（[Cargo.toml](Cargo.toml)、[Cargo.lock](Cargo.lock)）：
  - 全仓 `zip 9.10.1` 彻底告别 `deflate`（`zopfli`），`Cargo.lock` 净移除 **`zopfli 0.8.4`**，活跃树中 `bumpalo` 清零；
  - `WorDF` 的 `docxide-pdf` 关闭 `subsetter` 未使用的默认特性 `variable-fonts`，`Cargo.lock` 净移除旧版 **`font-types 0.11.3`**、**`read-fonts 0.39.2`**、**`skrifa 0.42.1`** 与 **`write-fonts 0.48.1`**，全仓字体栈与 `hayro-font` 合并为单版本；
  - `KindProbe` 将 `flate2` 从 `rust_backend` 切换至 `zlib-rs`。
- **仓内子包清理**：
  - [third_party/doxx/Cargo.toml](third_party/doxx/Cargo.toml)：`thiserror` 升至 `2.0`，Windows 全特性构建 `thiserror 1.0` 清零（Windows 活跃同名多版本组由 11 组降至 5 组：`getrandom`、`miniz_oxide`、`syn`、`windows-link`、`windows-sys`）；
  - [Cargo.toml](Cargo.toml) 与 [third_party/rwml/Cargo.toml](third_party/rwml/Cargo.toml)：根仓 `flate2` 改为 `default-features = false, features = ["zlib-rs"]` 并移除 `rwml` 冗余 `flate2`（`--no-default-features --features archive,hash,spreadsheet` 验证已无任何 `miniz_oxide`；`rwml/Cargo.lock` 减 25 行）；
  - [third_party/toss-sheet/Cargo.toml](third_party/toss-sheet/Cargo.toml)：`arboard` 关闭 `default-features = false` 剥离无用 `image-data`（`toss-sheet/Cargo.lock` 减 185 行）。
- **双端全量验收**（Rust `1.101.0`，`all.sh`）：
  - Windows x64：全功能 **584 通过 / 0 失败 / 7 忽略**、最小构建 **196 通过 / 0 失败 / 4 忽略**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**；`fmt --check` 与全部 6 组严格 Clippy 通过；发布版 EXE **`23,005,696` 字节**（较 `160beab2` **`-652.0 KiB`**，较已发布的 v0.1.6 `23,257,088` B 还净减 `245.5 KiB`）。
  - Linux WSL：全功能 **587 通过 / 0 失败 / 4 忽略**、`doxx` **72**、`toss-term-image` **24**；严格 Clippy 通过；发布版 **`35,728,328` 字节**（较 `160beab2` **`-745.9 KiB`**）。

## 2027-01-01 第四批 T0 应急功能收尾（独立 `.gz`/`.xz` 解压与 `toss info` 摘要 / `--json`）

基于 `31d2a170`，完成 2026-12-30 审查 T0 剩余两项零新增依赖功能（T0-5、T0-6），未新增任何第三方 crate，未发版。

- **T0-5 独立 `.gz` / `.xz` 单文件解压与校验**（[detection/mod.rs](src/detection/mod.rs)、[compressed.rs](src/backend/archive/libarchive/reader/compressed.rs)、[handlers/archive.rs](src/handlers/archive.rs)、[dispatch/mod.rs](src/dispatch/mod.rs)、[tests/archive/compressed.rs](tests/archive/compressed.rs)、[tests/disabled_features.rs](tests/disabled_features.rs)）：
  - 新增 `Kind::Compressed`（仅匹配独立 `.gz`/`.xz`，保留 `.tar.gz`/`.tar.xz`/`.tgz`/`.txz` 的 `Kind::Archive` 路由及非 TAR 拒绝契约）；
  - 复用 `GzDecoder` 与 96 MiB 内存上限 `Xz`，严格校验 `--max-file-bytes`/`--max-total-bytes`、CRC/footer、4 字节对齐零填充并拒绝尾随垃圾与拼接多流；同卷临时目录落盘后原子无覆盖发布；支持自动模式、`extract` 与 `test`，并拒绝 `--password-stdin`。
- **T0-6 `toss info` 格式摘要与 `--json`**（[json.rs](src/core/json.rs)、[info_probe.rs](src/core/info_probe.rs)、[info.rs](src/core/info.rs)、[inspect.rs](src/backend/inspect.rs)、[cli/mod.rs](src/cli/mod.rs)、[tests/info.rs](tests/info.rs)、[tests/pe_info.rs](tests/pe_info.rs)）：
  - 抽离零依赖 RFC 8259 转义供 `list --json` 与 `info --json` 共用；
  - 显式 `toss info` 新增有界、只读、FIFO 安全、损坏静默降级的格式摘要（PNG/JPEG/GIF/BMP/WebP/ICO/TIFF 尺寸与页数/动图标记、PDF 版本/页数/加密状态、WAV/FLAC 音频头、ZIP EOCD 条目数与归档/压缩格式），并支持单行 NDJSON 输出（完整保留 PE/MSI 字段与 `--verify-signature` 兼容）。
- **双端全量验收**（Rust `1.101.0`）：
  - Windows x64：全功能 **584 通过 / 0 失败 / 7 忽略**、最小构建 **196 通过 / 0 失败 / 4 忽略**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**；`fmt --check` 及全特性/最小/单项特性（含 `archive`/`pdf`/`inspect`/`epub`/`word`/`word-pdf`）严格 Clippy 全部通过；发布版 EXE `23,673,344` 字节（较 `31d2a170` +59.5 KiB）。
  - Linux WSL（`lin.sh`）：全功能 **587 通过 / 0 失败 / 4 忽略**、`doxx` **72**、`toss-term-image` **24**；严格 Clippy 通过；发布版 `36,492,096` 字节（较 `31d2a170` +43.0 KiB）。

## 2026-12-31 第三批 T0 应急功能拓展与 CLI 回归补强

基于 `49c62c58`，落地 2026-12-30 审查第三批中的 4 项零新增依赖 T0 能力及图片 CLI 回归测试，未新增任何第三方 crate，未发版。

- **T0-1 轮换日志与常见无后缀文本**（[sample.rs](src/backend/text_reader/sample.rs)、[boundary.rs](tests/text_reader/boundary.rs)）：`eligible` 放开 `.log.N`/已知文本后缀加纯数字轮换后缀（如 `app.log.1`、`app.log.20261231`、`syslog.2`）与常见无后缀文本文件名白名单（`README`、`LICENSE`、`Makefile`、`Dockerfile` 等），保持符号链接/FIFO 拒绝、`Kind::Unknown` 路由与 64 KiB 严格采样边界不变。
- **T0-2 多页 TIFF 翻页**（[raster.rs](src/platform/raster.rs)、[windows/image/{decode.rs,mod.rs}](src/platform/windows/image/decode.rs)、[portable/image/{tiff.rs,decode.rs,mod.rs}](src/platform/portable/image/tiff.rs)、[samples.rs](src/platform/raster/samples.rs)）：`Source::Tiff` 复用 PDF 页面导航模型（上限 1,024 页，`Left`/`Right` 与 `PgUp`/`PgDn` 翻页）；单页 TIFF 保持目录相邻图片浏览不变；双端补合成双页 TIFF 逐页像素断言，并同步修正 `tiff.rs` `LimitsExceeded` 报错文案为 `512 MiB decoder buffer`。
- **T0-3 `toss hash` 单遍多摘要**（[Cargo.toml](Cargo.toml)、[cli/mod.rs](src/cli/mod.rs)、[dispatch/mod.rs](src/dispatch/mod.rs)、[handlers/hash.rs](src/handlers/hash.rs)、[tests/hash.rs](tests/hash.rs)）：新增可选 `--sha256`、`--sha1`、`--crc32` 标志，默认 `toss hash <file>` 仍输出裸 64 位 SHA-256 保持完全兼容；指定任意算法标志时单遍流式计算并按固定顺序输出带标签的 `<alg>:<hex>`（避免弱哈希误用）；验证独立 `--no-default-features --features hash` 严格 Clippy 通过。
- **T0-4 `toss list --json` 与 `--filter`**（[cli/mod.rs](src/cli/mod.rs)、[dispatch/mod.rs](src/dispatch/mod.rs)、[handlers/archive.rs](src/handlers/archive.rs)、[tests/archive.rs](tests/archive.rs)）：新增 `--filter <text>` 子串过滤与 `--json`（零新依赖 RFC 8259 转义，输出 `{"archive":...,"entries":[{"type":...,"size":...,"path":...}]}`），与 `--password-stdin` 兼容并补充 CLI 与解析器单测。
- **图片端到端 CLI 回归**（[tests/image.rs](tests/image.rs)）：新增损坏 TIFF/ICO/WebP（exit 6）、不支持 TIFF 压缩（exit 3）及 Linux 无头模式有效 TIFF/ICO/WebP 解码后无显示拒绝（exit 3）用例。
- **双端全量验收**（Rust `1.101.0`，`all.sh`）：
  - Windows x64：全功能 **572 通过 / 0 失败 / 7 忽略**、最小构建 **192 通过 / 0 失败 / 4 忽略**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**；根仓及子包格式检查与全部 6 组严格 Clippy 通过；发布版 EXE `23,612,416` 字节（较 `49c62c58` +20.5 KiB）。
  - Linux WSL：全功能 **575 通过 / 0 失败 / 4 忽略**、`doxx` **72**、`toss-term-image` **24**；严格 Clippy 通过；发布版 `36,448,072` 字节（较 `49c62c58` +26.4 KiB）。

## 2026-12-31 第二批首屏与热路径性能优化

基于 `c889a477`，完成 2026-12-30 审查第二批中的 6 项性能优化（`third_party/rwml` 公式/排版 hints 大裁剪暂留独立专题），未新增依赖，未发版。

- **图片浏览与便携绘制**（[detection/mod.rs](src/detection/mod.rs)、[handlers/image.rs](src/handlers/image.rs)、[paint.rs](src/platform/portable/image/paint.rs)、[image/window.rs](src/platform/portable/image/window.rs)、[media/window.rs](src/platform/portable/media/window.rs)）：`siblings` 改为 `detection::is_sibling_image`，已知图片/非图片后缀零磁盘 I/O，仅无后缀或未知后缀做 16 字节头探测；便携图片绘制改为仅填充图像外四条边距并复用 `columns` 缓冲；图片与媒体窗口均缓存 `surface_size`，尺寸未变时不重复调用 `surface.resize()`。
- **文本阅读器**（[sample.rs](src/backend/text_reader/sample.rs)、[scan.rs](src/backend/text_reader/scan.rs)、[window.rs](src/backend/text_reader/window.rs)、[model.rs](src/backend/text_reader/model.rs)、[tests.rs](src/backend/text_reader/tests.rs)）：UTF-8 采样改为零分配 `std::str::from_utf8` 前缀校验（省去 192 KiB 临时分配）；换行索引采用 8 字节 SWAR 扫描；`Search::feed` 在 `pending` 为空时直接切片扫描；`Window` 增加未消费块续解与 64 行上下邻接缓存，支持垂直增量滚动，并修复 `hit()` 跳转对 `window.left`/`pending` 的状态耦合，新增多步上下滚回归测试。
- **电子表格流式读取与 TUI**（[cells_reader.rs](third_party/calamine/src/xlsx/cells_reader.rs)、[toss.patch](third_party/calamine/toss.patch)、[xlsx_stream.rs](third_party/toss-sheet/src/xlsx_stream.rs)、[tui.rs](third_party/toss-sheet/src/tui.rs)）：在 `calamine::XlsxCellReader` 暴露 `next_cell_with_formula_and_style_id`，`toss-sheet` 的 `load_formatted` 合并为单遍 XML 流式读取值/样式/公式（省去第二遍 ZIP 解压与 XML 解析）；TUI 事件循环引入 `dirty` 标志，空闲时不重复重绘。
- **Linux 便携媒体播放**（[media_shim.c](src/platform/portable/media/media_shim.c)、[decoder.rs](src/platform/portable/media/decoder.rs)、[engine.rs](src/platform/portable/media/engine.rs)）：`publish_video` 接入 UHD 多线程 `sws_scale_frame`（`av_buffer_create` 零拷贝包装外部目标缓冲），新增 `toss_media_next_into` 与 `Decoder::next_into` 直接写入调用方复用 `Vec<u8>` 消除每帧 `memcpy`；`engine.rs` 增加 `spare_audio` 复用池并将 `output.delay_frames()` 移至共享锁外。
- **Windows 目录打包遍历**（[directory/windows.rs](src/platform/archive_fs/directory/windows.rs)、[directory/unix.rs](src/platform/archive_fs/directory/unix.rs)、[directory.rs](src/platform/archive_fs/directory.rs)、[directory_walk.rs](src/backend/archive/libarchive/directory_walk.rs)）：新增 `ArchiveDir::entries()`，Windows 改用 `FileDirectoryInformation`（64 KiB 缓冲 + 复用 `Vec<u16>`）一次批量返回文件名、类型、大小与修改时间，消除目录遍历期逐文件的 `NtCreateFile` + `metadata` + close 三次内核往返；保留 `FILE_ATTRIBUTE_REPARSE_POINT`/`FILE_ATTRIBUTE_DEVICE` 检查与单测对照。
- **双端全量验收**（Rust `1.101.0`，`all.sh`）：
  - Windows x64：全功能 **566 通过 / 0 失败 / 7 忽略**、最小构建 **189 通过 / 0 失败 / 4 忽略**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**；根仓及子包格式检查与全部 6 组严格 Clippy 通过；发布版 EXE `23,591,424` 字节。
  - Linux WSL：全功能 **569 通过 / 0 失败 / 4 忽略**、`doxx` **72**、`toss-term-image` **24**；严格 Clippy 通过；发布版 `36,421,064` 字节。

## 2026-12-31 第一批性能与依赖卫生收口

基于 `ea50fcaf`，落实 2026-12-30 审查第一批零风险性能与依赖/文档卫生改动，未升级外部依赖版本。

- **原生构建优化**（[build.rs](build.rs)、[archive.rs](build_support/archive.rs)、[fingerprint.rs](build_support/fingerprint.rs)、[windows.rs](build_support/ffmpeg/windows.rs)）：`ZLIB_OPTIONS` 与 `XZ_OPTIONS` 补 `-DCMAKE_BUILD_TYPE=Release`、`XZ_OPTIONS` 补 `-DXZ_NLS=OFF`，非 MSVC 平台补 `-DCMAKE_C_FLAGS_INIT=-ffunction-sections -fdata-sections`；修正 `CARGO_CFG_TARGET` 为 `TARGET`，纳入 `CC`/`CFLAGS` 监听与指纹。WSL `objdump -d` 复核新缓存 `liblzma.a`（`lzma_code`）与 `libz.a`（`inflate`）均已为寄存器优化代码（不再为 `-O0`）。
- **归档解密热路径**（[crypto.rs](src/backend/archive/libarchive/crypto.rs)、[source.rs](src/backend/archive/libarchive/source.rs)、[encrypted_rar.rs](src/backend/archive/libarchive/encrypted_rar.rs)）：WinZip AES 密钥扩展移出块循环并补多块原地重叠回归测试；加密 RAR 读回调改用 `Source::read_at_raw` 从 `BufReader` 直接拷贝，消除整缓冲 `memset(0)` 与同偏移冗余 `seek`，补顺序/随机偏移原始读取单测。
- **终端图像与阅读器探测**（[toss-term-image](third_party/toss-term-image/src/lib.rs)、[halfblocks.rs](third_party/toss-term-image/src/protocol/halfblocks.rs)、[kitty.rs](third_party/toss-term-image/src/protocol/kitty.rs)、[picker.rs](third_party/toss-term-image/src/picker.rs)、[doxx/ui.rs](third_party/doxx/src/ui.rs)）：Halfblocks 改为单次缩放并免拷贝读取 RGB/RGBA；Kitty 对不透明 RGB 改走 `f=24`（32×32 RGB 单块传输）；`shrink()` 改用 `as_chunks` 快速扫描透明通道；`tmux allow-passthrough` 进程级 `Once` 去重；`doxx` 无可显示图片文档跳过终端能力探测。
- **依赖与文档卫生**：本仓 5 处清单的 `zip` 特性统一由 `deflate` 切至 `deflate-flate2-zlib-rs`（`epub,word,spreadsheet` 组合已验证无 `zopfli`），`doxx`/`toss-sheet` 子锁文件移除 `zopfli`，并写出外部仓任务书（`docs/zip-deflate-flate2/`）；清理 `scripts/release-licenses/index.json` 4 条陈旧项及 5 个孤立许可文件；同步 `THIRD_PARTY_NOTICES.md`、`third_party/UPSTREAM.md`、`README.md`、`RELEASING.md` 与 `TESTING.md`。
- **双端全量验收**（Rust `1.101.0`）：
  - Windows x64：全功能 **563 通过 / 0 失败 / 7 忽略**、最小构建 **188 通过 / 0 失败 / 4 忽略**、`doxx` **70**、`rwml` **288**、`toss-term-image` **24**、`toss-sheet` **117**；根仓及子包格式检查与全部 6 组严格 Clippy 通过；发布版 EXE `23,568,384` 字节。
  - Linux WSL：全功能 **566 通过 / 0 失败 / 4 忽略**、`doxx` **72**、`toss-term-image` **24**；严格 Clippy 通过；发布版 `36,390,456` 字节（较 `ea50fcaf` 减少约 47 KiB）。
  - `term-image-compare`：Kitty 728/728、iTerm2 728/728、Sixel 全部 0 差异；Halfblocks 因由二次缩放优化为单次缩放存在预期重采样差异。

## 2026-12-27 审查可选加固项修复（M4、M6、M11）

基于 `d42b4359`，完成 2026-12-27 审查核实表中的全部 3 项可选修复（M4、M6、M11），未改动核实表标记不动项，未变更依赖。

- **M4**（[tiff.rs](src/platform/portable/image/tiff.rs)）：`refused()` 将 `TiffError::LimitsExceeded` 映射为 `TossError::Other`（不再报成文件损坏），将除 `UnexpectedEof` 外的 `TiffError::IoError` 统一走 `TossError::from_io`；`UnexpectedEof` 仍映射为 `CorruptInput`（退出码 6）；保留既有 512 MiB 解码/中间缓冲上限，未拒绝可打开大图。新增单元测试覆盖 `LimitsExceeded`、`PermissionDenied`、`IoError` 与 `UnexpectedEof`。
- **M6**（[picker.rs](third_party/toss-term-image/src/picker.rs)）：保留 `tmux set -p allow-passthrough on` 调用，将阻塞 `child.wait()` 改为 200 ms 短超时轮询（每 5 ms `try_wait`），超时后 `kill()` 并 `wait()` 回收子进程后照常返回显示图片。新增跨平台单元测试覆盖超时终止回收与快速正常退出。
- **M11**（[sample.rs](src/backend/text_reader/sample.rs)、[source.rs](src/backend/text_reader/source.rs)、[text.rs](src/handlers/text.rs)）：新增 `sample_sized` 与 `Source::byte_len()`，对 BOM 判定为 UTF-16 LE/BE 且总字节数为奇数的文件在进入终端界面前即拒绝并返回退出码 3（与小文件一致）。新增 [boundary.rs](tests/text_reader/boundary.rs) 与 [terminal.rs](tests/text_reader/terminal.rs)（Linux PTY）回归测试。
- **专项与双端全量验收**（Rust `1.101.0`）：
  - WSL Linux 伪终端实测 `.sandbox-test/audit-repro/files/odd16.txt`（88,003 B）与 `odd16small.txt`（883 B）：均以退出码 3 退出、`stdout_len = 0`、输出 `unsupported format`。
  - WSL Linux 无显示环境实测 `m4-big.tif`（exit 1，`image exceeds the native viewer limit`）、`m4-bigdecl.tif`（exit 6，截断输入）、`m4-512.tif`（正常解码，无显示环境返回 exit 3）；`audit-repro/check.py` 全部 `OK`（exit 0，子进程峰值 12 MiB）。
  - Windows x64：全功能 **561 通过 / 0 失败 / 7 忽略**、最小构建 **188 通过 / 0 失败 / 4 忽略**、`doxx` **69**、`rwml` **288**、`toss-term-image` **23**、`toss-sheet` **117**；根仓及 `toss-term-image` 格式检查与全部 6 组严格 Clippy 通过；发布版 EXE `23,550,464` 字节。
  - Linux WSL（`lin.sh`）：全功能 **564 通过 / 0 失败 / 4 忽略**、`doxx` **71**、`toss-term-image` **23**；严格 Clippy 通过；发布版 `36,438,560` 字节。

## 2026-12-27 审查必修项修复（TIFF 与 DOCX 列表编号）

基于 `4d9b9db6`，完成 2026-12-27 审查核实表中全部 4 项必修修复（H2、M2、M1、M3），未改可选与未列项，未变更依赖。

- **H2**（[tiff.rs](src/platform/portable/image/tiff.rs)）：将 `has_alpha` 与 `premultiplied` 同步收紧为 `channels >= 2`，并增加 `channels == 0` 保护；单通道灰度 TIFF 携带 `ExtraSamples` 1 或 2 时不再越界读取第二通道，按不透明灰度显示。
- **M2**（[tiff.rs](src/platform/portable/image/tiff.rs)）：对 `3`、`5`、`6`、`7` 位及 `0`/`>16` 位样本直接以退出码 3 拒绝，并在 `eight_bits` 中改用 `u32` 缩放，消除非字节对齐位深的错算与调试版下溢 panic。
- **M1**（[numbering.rs](third_party/doxx/src/document/parsing/numbering.rs)）：罗马数字超出 `1..=3999` 时回退十进制；`start_override` 经 `u32::try_from(...).unwrap_or(u32::MAX)` 防 64 位截断；列表与标题计数改用饱和加法；字母编号仅接受 `1..=26`（含 `0` 回退十进制）。
- **M3**（[decode.rs](src/platform/windows/image/decode.rs)）：`stored_short` 改为 `stored_unsigned`，区分标签缺失（`WINCODEC_ERR_PROPERTYNOTFOUND` 才走默认值）与异类型标签；支持读取 `VT_UI1` / `VT_UI2` / `VT_UI4` 及多值标签的 `VT_VECTOR` 首元素。LONG/BYTE 型压缩标签按实际值校验白名单（未知码返回退出码 3，LONG 型 `1` 正常解码）；LONG 及多值 `ExtraSamples = 0` 正确走 `32bppBGRA` 并置不透明。
- **专项复现验收**（[.sandbox-test/audit-repro/](.sandbox-test/audit-repro/)，未入库）：
  - WSL Linux 发布版运行 `check.py`：全部用例 `OK`（exit 0）；`h2-extra1` / `h2-extra2` / `h2-extra2-1bit` / `h2-extra2-16` / `m2-gray4bands` / `m2-gray3-extra2` 与全部 `mix-*.tif` 无崩溃；`roman200.docx` 输出由 400 MB 降至 2,800 B，子进程内存峰值 12 MiB；`roman.docx`（70 B）、`roman4e9.docx`（70 B）、`wrap.docx`（42 B）均为 exit 0。
  - WSL Linux 发布版运行 `m2-grey3/5/6/7.tif`：均以退出码 3 拒绝（`TIFF with {3,5,6,7}-bit samples`）；`m3-comp-long.tif` / `m3-comp-byte.tif` 均以退出码 3 拒绝；`m3-comp-long-none.tif` 正常。
  - Windows 发布版运行 `m3-comp-long.tif`（34925）、`m3-comp-byte.tif`（200）、`m3-comp-short.tif`（34925）均以退出码 3 拒绝；`roman.docx` / `roman200.docx` / `roman4e9.docx` / `wrap.docx` 均 exit 0 且输出有界。
  - 新增入库回归测试：[samples.rs](src/platform/raster/samples.rs)（双端覆盖单通道 1/8/16 位灰度 + `ExtraSamples` 1/2 及 LONG 型压缩 `1` / `34925`）、[decode.rs](src/platform/windows/image/decode.rs)（Windows 覆盖 BYTE 型未知压缩、5 通道 `ExtraSamples=[0, 0]` 与 LONG 型 `ExtraSamples=0` 精确像素）、[tiff.rs](src/platform/portable/image/tiff.rs)（Linux 调试版覆盖 3/5/6/7 位灰度返回 `NotImplemented`）、[numbering.rs](third_party/doxx/src/document/parsing/numbering.rs)（4 项单测覆盖罗马数字上限、字母 0/越界、`u32::MAX` 饱和与 64 位 `start_override` 截断）。
- **双端全量验收**（`bash .agents/checks/all.sh`，Rust `1.101.0`）：
  - Windows x64：全功能 **560 通过 / 0 失败 / 7 忽略**、最小构建 **187 通过 / 0 失败 / 4 忽略**、`doxx` **69**、`rwml` **288**、`toss-term-image` **22**、`toss-sheet` **117**；根仓及 `toss-term-image` 格式检查与全部 6 组严格 Clippy（含 `epub`、`word`、`word-pdf`、`""`）通过；发布版 EXE `23,548,928` 字节。
  - Linux WSL：全功能 **561 通过 / 0 失败 / 4 忽略**、`doxx` **71**、`toss-term-image` **22**；严格 Clippy 通过；发布版 `36,435,872` 字节。
- **未覆盖**：未在 Windows GUI 窗口中人工点开 `.sandbox-test/audit-repro/files/` 的 4 个正常渲染样本（已通过 `decode.rs` / `samples.rs` 对等合成样本的逐像素断言验证）。

## 2026-12-27 真实 Linux 服务器

在三台真实服务器上运行 v0.1.6 发布程序，以及由 `e5806635` 加下述修复编译的发布配置测试（EL8 容器编译，关闭 LTO）。

| 机器 | 系统 | CPU | 内存上限 |
|---|---|---|---|
| 美国 | Ubuntu 24.04，glibc 2.39 | Intel Sandy Bridge，无 AVX2 | 1200 MiB |
| 香港 | Ubuntu 24.04，glibc 2.39 | AMD Zen 3，单核 | 384 MiB |
| 中国 | Rocky Linux 9.9，glibc 2.34 | AMD Zen 2 | 2600 MiB |

- 三台都是测试 560 项通过、4 项忽略，发布程序冒烟检查 32 项通过。任务内存峰值不超过 182 MiB。
- 发布程序处理 367 项固定样本（解压、列表、校验、表格导出、文档文字、打包、分卷、哈希），退出码和内容与本机 WSL 完全一致。
- 修复：`media_shim.c` 的声道布局未初始化就传给 `av_channel_layout_copy`，后者先释放旧内容，可能释放垃圾指针。用 Debian 13 容器演练时，测试程序解码音频每次都崩溃，修复后 27 项媒体测试通过。v0.1.6 含有同样的代码，但在 Debian 12、13 和 Ubuntu 24.04、26.04 上播放 FLAC、MP3、WAV 各 3 次没有崩溃。
- Rocky Linux 上用临时镜像比较文件系统：ext4 和 XFS 各 560 项通过。FAT32 为 550 项通过、10 项失败，都因为 FAT32 不支持符号链接、命名管道、权限位和带冒号的文件名，Toss 对这类文件名报错退出，不留半成品。
- XFS 和 FAT32 剩余约 3 MB 时解压 6.4 MB 的 ZIP 和 tar.gz：先提示空间不足并停止；接受风险后写满即报错，半成品被清理。FAT32 上只差大小写的两个文件名会被拒绝，不会互相覆盖。
- 未覆盖：服务器没有桌面和声卡，未测窗口和真实声音输出。未做长时间破坏测试。

## 2026-12-27 TIFF 和 ICO 图片

图片窗口、Linux 终端回退和目录浏览支持 TIFF 和 ICO。Windows 用系统自带的 WIC，Linux 的 TIFF 直接用 `tiff 0.11.3`（[tiff.rs](src/platform/portable/image/tiff.rs)），不经过 `image` 的适配层，因为后者不支持调色板、2/4 位灰度、灰度加透明度和 JPEG 压缩常用的 YCbCr。`Cargo.lock` 没有新增包。ICO 在两端都由 [ico.rs](src/platform/raster/ico.rs) 挑出最大的一张，大小相同时取色深最高的。

`.tif`、`.tiff`、`.ico` 按后缀识别；没有后缀的文件看文件头。后缀写成别的（如 `.dat`、`.nef`）不当作图片，免得误开相机 RAW。

- 用 Pillow 和手写脚本生成 108 个 TIFF、15 个 ICO，覆盖 1 至 16 位、两种字节序、调色板、分块、分平面、透明度、8 种方向和多种压缩，两端解码后逐像素比对。能读的样本中，除 Windows 的 CMYK（WIC 使用色彩配置）、CCITT RLE 和下述遮罩问题外，差异不超过 3；`I16` 的参考图本身不准，两端结果一致。
- 本机 250 个真实 `.ico`：247 个两端一致（每通道差异不超过 2），另外 3 个内容不是图标，两端都拒绝。
- 对照中发现并修复：透明通道全为 0 的旧式 32 位图标在 Linux 上整张不可见；遮罩和透明通道不一致时两端显示不同；WIC 遇到不认识的压缩方式只给出全黑图片，现在以退出码 3 说明；WIC 把用途未标明的第四通道当成透明度。
- 随机破坏样本：Linux 两轮共约 40 万次、Windows 775 次，没有崩溃，最慢一次 0.4 秒。Windows 这一轮在上述修复之前。
- Windows x64、Rust 1.101.0：全特性 559 项通过、7 项忽略，最小构建 187 项通过、4 项忽略。Ubuntu 26.04 WSL：全特性 560 项通过、4 项忽略。两端严格 Clippy 和格式检查通过。
- 发布版在 Windows 和 WSLg 的真实窗口中打开了 TIFF 和 ICO。
- WSLg 的已有问题：反复打开 256×256 的图片时，它的 Weston 会段错误，Toss 随之以退出码 1 结束。v0.1.6 打开同尺寸 PNG 也能复现，独立 Linux 桌面未测。
- 发布版 EXE 为 23,548,416 字节，比 v0.1.6 大 83 KiB。Linux 为 36,434,720 字节，比 `b8a94e28` 的同类构建大约 495 KiB。
- 限制：多页 TIFF 只显示第一页，不应用内嵌色彩配置（WIC 处理 CMYK 时除外）。Linux 不支持 CCITT Group 3 和 RLE。Windows 不支持未压缩的 YCbCr，CCITT RLE 会黑白颠倒。两端都不支持 LZMA 和 WebP 压缩的 TIFF。

## 2026-12-26 Linux 图片窗口键盘缩放

Linux 图片窗口支持 `+` / `-` 缩放，规则与 Windows 相同：每次按键等于滚轮一格（12%），以窗口中心为锚点，范围 25%–400%。主键盘不论是否按 Shift 都有效，数字键盘也有效。PDF 和 Word 原图共用这个窗口。控制台的按键说明现在两个平台一致。

- WSLg 的 X11 窗口中用 XTest 逐个按键并读回像素：`=`、`Shift`+`=`、数字键盘 `+`、`-`、`Shift`+`-`、数字键盘 `-` 每次都按一格缩放，位置符合中心锚点，连按停在 400%，`F` 恢复适应窗口，`Esc` 退出码 0。
- 多轮测试中有几轮整个窗口收不到任何按键，包括原有的 `F` 和 `1`。加上焦点记录后再出现时，WSLg 已把 X 焦点收走（焦点为 `0x0`）；更早几轮没有记录，推测原因相同。焦点未丢失的完整一轮全部通过。
- 未验证：Wayland 原生窗口、非美式键盘布局，以及独立的 Linux 桌面。

## 2026-12-26 EPUB 内嵌 WebP 图片

EPUB 阅读器支持暂存、终端预览和按 Enter 打开内嵌 WebP 图片，动图显示第一帧，大写 `.WEBP` 扩展名同样有效。[epub.rs](src/backend/epub.rs) 的 `Images::stage` 加入 `webp`，沿用单图 8 MiB、总计 32 MiB 和 128 张上限；[handlers/epub.rs](src/handlers/epub.rs) 不再在仅启用 `epub` 特性时关闭终端预览暂存；`third_party/doxx` 为 `image 0.25.10` 开启 `webp` 特性，复用根 `Cargo.lock` 中已有的 `image-webp 0.2.5`，未新增包或更改版本。因 DOCX 媒体提取不按扩展名过滤，DOCX 内嵌 WebP 也会随之解码显示；旧版 `.doc` 仍仅限 PNG/JPEG。

- Windows x64、Rust 1.101.0（`--locked --offline`）：
  - `epub` 特性测试 194 项通过、4 项忽略；
  - `epub,word,image` 特性测试 312 项通过、4 项忽略；
  - `third_party/doxx` 独立测试 65 项通过；
  - `epub` 与 `epub,word,image` 全目标严格 Clippy 及 `cargo fmt --check` 通过。
- 覆盖 EPUB 中的无损、有损、透明、动图首帧、大写 `.WEBP`、截断/损坏数据、超宽头（40000×4）、超过单图 8 MiB 暂存上限和超过 128 张上限，以及 `doxx` 的尺寸、像素、单图与累计解码字节限制。
- 随后在 Windows 和 WSL 跑过全特性测试与发布版构建。Linux 发布版在 Windows Terminal 中以 sixel 显示了有损、无损、透明、动图、大写扩展名和损坏样本，并打开了原图。未在 Linux 图形窗口中打开。

## 2026-12-22 WebP 图片

图片窗口、Linux 终端回退和目录浏览支持 WebP。Windows 和 Linux 共用 [webp.rs](src/platform/raster/webp.rs)，按文件头识别，其余格式仍走原解码器。Windows 自带的 WIC 需要应用商店扩展才能读 WebP，因此不依赖它。新增依赖 `image-webp 0.2.5`，`Cargo.lock` 只多这一个包。支持有损、无损、透明和 EXIF 方向，动图显示第一帧，不应用内嵌色彩配置。EPUB 和 Word 内嵌的 WebP 不在本次范围。

- Windows x64、Rust 1.100.1。全特性测试 492 项通过、7 项忽略，最小构建 182 项通过、4 项忽略。严格 Clippy 和格式检查通过。
- 发布版在私有桌面的真实窗口中打开 WebP 和 PNG，各 14 项像素与按键检查通过。
- 与 Pillow 内置的 libwebp 对照 42 张生成图片，覆盖有损、无损、透明和 1×1 至 4000×3000 的尺寸，可见像素无差异。1200 万像素的图片只比对前 100 万像素。
- 随机改动 5 个样本 40 秒，开启溢出和调试检查，约 266 万次解码无 panic，最慢一次 0.51 秒。
- Ubuntu 26.04 WSL、Rust 1.100.1，启用 `image,pdf,content-detection`，主程序单元测试 168 项通过。伪终端正常应答查询时，PNG 和 WebP 均可显示，按一次 `q` 退出并恢复终端。未测 Linux 图形窗口。
- Windows 全特性发布版 EXE 从 25,572,352 增至 25,799,168 字节，增加 221.5 KiB。Linux 仅启用 `image,pdf` 的发布版从 10,915,944 增至 11,155,216 字节，增加 233.7 KiB。
- 已有问题：终端完全不应答查询时，Linux 终端回退按 `q` 无法退出，PNG 同样如此。

## 2026-12-22 Windows 图片窗口键盘缩放

图片、PDF 和 Word 原图共用的 Windows 窗口支持 `+` / `-` 缩放，主键盘和数字键盘均可，主键盘的 `=` 不需要按 Shift。每次按键等于滚轮一格（12%），以窗口中心为锚点，沿用 25%–400% 的范围和手动缩放规则。控制台的按键说明只在 Windows 列出这两个键，Linux 窗口尚未支持。

- Windows x64、Rust 1.100.1。全特性测试 484 项通过、7 项忽略，最小构建 182 项通过、4 项忽略。严格 Clippy 和格式检查通过。
- 发布版在私有桌面打开真实窗口，按窗口像素核对 14 项，全部通过。覆盖两组按键的放大与还原、中心锚点、与滚轮一格逐像素范围一致、调整窗口后保持比例、`F` 恢复适配、上下限和 Esc 退出。按键以窗口消息发送，只用独立 PNG 测试，未单独打开 PDF 和 Word 原图窗口。
- Ubuntu 26.04 WSL、Rust 1.100.1，启用 `image,pdf`，主程序单元测试 157 项通过。
- 发布版 EXE 为 25,572,352 字节，比同目录构建的上一版增加 512 字节。

## 2026-12-22 查看 GBK 文本

交互式 `view` 可打开 GBK、GB2312 和 GB18030 文本，标题栏显示 `gb18030`。有 BOM 时只按 BOM 解码，无 BOM 时先试严格 UTF-8，失败后才试 GB18030。GB18030 样本须严格解码成功、不含私用区字符，且至少一半非 ASCII 字符属于 GB2312 符号区或一级汉字。按 `r` 重载时重新判断编码。后缀、分类优先和重定向规则不变。

- 会拒绝的样本包括 Big5、Shift-JIS、Windows-1251、Windows-1252，以及在任意位置插入一个坏字节的 UTF-8 中文。
- 已知限制：这是推断，EUC 编码的日文和韩文可能被当成中文。前 64 KiB 全为 ASCII 时按 UTF-8 打开，后面遇到 GBK 字符返回 6。全由生僻字组成的极短文本可能被拒绝。
- Windows x64、Rust 1.100.1。全特性测试 483 项通过、7 项忽略，最小构建 182 项通过、4 项忽略。严格 Clippy 和格式检查通过。
- Windows 全特性发布版在独立隐藏控制台通过 20 个样本。GBK 的 `.ini`、约 3.8 MB 的 `.txt` 和含四字节字符的 `.srt` 正常显示中文，Big5 和 Latin-1 按预期返回 3。控制台模式和原屏幕均恢复。
- Ubuntu 26.04 WSL、Rust 1.100.1，启用 `text-reader,content-detection`。定向测试 160 项通过、1 项忽略，另通过 18 次原有伪终端调用和 10 个格式样本。
- 发布版 EXE 为 25,571,840 字节，比同目录构建的上一版增加 1 KiB。

## 2026-12-22 版本参数与更多文本后缀

`toss --version` 和 `-V` 输出 `toss <版本>`，仅在作为唯一参数时有效。带其他参数、或放在动词后面时返回 2，`toss -- --version` 仍按路径处理。

交互式 `view` 的后缀从 `.log`、`.txt` 扩展到 Markdown、JSON、XML、HTML、YAML、TOML、INI、字幕、补丁和常见脚本与源码，完整清单见 [sample.rs](src/backend/text_reader/sample.rs)。分类优先、64 KiB 采样、单文件、双端终端和拒绝符号链接的规则不变。自动模式和 `info` 仍显示元数据，重定向仍返回 3。无后缀文件、`.log.1` 和 GBK 文本仍不支持。

- Windows x64、Rust 1.100.1。全特性测试 479 项通过、7 项忽略，最小构建 179 项通过、4 项忽略。全目标全特性严格 Clippy 和格式检查通过。
- Windows 全特性发布版在独立隐藏控制台通过 16 个样本。13 个正常显示并退出，包括 UTF-16 的 `.reg` 和单行 2 MiB 的 JSON。3 个按预期返回 3，分别是使用 `.ts` 后缀的二进制数据、GBK 的 `.ini` 和 `.bin`。控制台模式和原屏幕均恢复。
- Ubuntu 26.04 WSL、Rust 1.100.1，启用 `text-reader,content-detection`。定向测试 156 项通过、1 项忽略。原有 18 次伪终端调用和新增 9 个格式样本通过。原脚本以 `data.json` 作为拒绝样本，已改为 `data.bin`。
- 发布版 EXE 为 25,570,816 字节，v0.1.3 发布附件为 25,567,744 字节。两者构建目录不同，差值 3 KiB 仅供参考。

## 2026-12-20 共享 KindProbe 文件探测入口

普通文件分类和交互文本阅读共用 [classify_open](src/detection/mod.rs)，KindProbe 与文件头回退读取同一个已打开的文件。路径入口先检查普通文件，内容识别开启时也核对文件句柄的元数据。复合后缀继续按 KindProbe 的规则提示，Toss 仍沿用原有后缀分派。

### Windows 发布体积

Rust 1.100.1、静态 CRT，工作区路径以及目标目录相同，分别以全特性 release 构建。接入后通过 `cargo rustc` 给主程序增加 `/MAP`，核对 ZIP/OOXML 与 CFB 的代表性检测函数均只剩一处符号地址。

| 构建 | EXE 字节数 | 代码段字节数 |
| --- | ---: | ---: |
| 接入前 `1a8c3aad` | 25823744 | 19660800 |
| 接入后工作区 | 25564672 | 19433984 |
| 减少 | 259072（253 KiB） | 226816（221.5 KiB） |

### 回归验证

- Windows 最小构建 177 项通过、4 项忽略，全特性 476 项通过、7 项忽略。仅启用内容识别、仅启用文本阅读、同时启用二者亦通过。严格 Clippy 与格式检查通过。
- WSL 四种配置的相关测试合计 606 项通过、4 项手动测量忽略，两个文本配置合计 36 次伪终端交互通过。覆盖 FIFO 及其链接、普通文件链接、同名路径替换、Office 结构识别和终端模式恢复。
- Windows 发布构建前后完成 103 组命令对照，标准输出、标准错误与退出码一致。私有控制台 28 个交互样本符合预期，11 个打开、16 个拒绝、1 个延迟解码失败，全部核对了终端恢复。

## 2026-12-20 阅读器代码段归因与首屏分段计时

### 主程序代码段增长来源

Windows x64、Rust 1.100.1、静态 CRT、全特性 release。沿用下节的两个相邻提交、同一临时路径和相同构建输入。用 `cargo rustc` 为主程序链接增加 MSVC `/MAP`，两版 `.text` 的大小及 SHA-256 分别与上轮发布构建完全一致。用 `rustc-demangle` 还原符号，按链接地址排序、合并同址别名，各符号起点至下一起点的跨度只计一次。再用 PE 异常表中的起止地址核验主要函数。跨度含对齐和部分无名代码，泛型按符号包含的类型归类，不能当作各依赖库的精确独占体积。

| 符号分组 | 代码段净增 KiB |
| --- | ---: |
| 含 KindProbe 的检测及泛型代码 | 209.22 |
| 阅读器后端和文本处理入口 | 50.85 |
| Crossterm | 12.55 |
| quick-xml | 9.11 |
| Ratatui | 8.67 |
| 其余及跨组别名合计 | 16.60 |
| 合计 | 307.00 |

[普通路径分类与已打开文件分类](src/detection/mod.rs) 分别调用 `kindprobe::detect_path_core` 和 `kindprobe::detect_reader_core`。锁定的 KindProbe `2233899` 内部也从路径入口调用 `detect_reader_core::<File>`。接入后，链接映射显示 KindProbe 与 Toss 分别生成了一组文件检测泛型代码。含 KindProbe 的符号增量中，ZIP/OOXML 约 128.69 KiB，CFB 约 48.20 KiB。下表列出三处可核对的符号跨度，单位为字节。

| 函数 | 接入前 | 接入后 | 临时共享入口 |
| --- | ---: | ---: | ---: |
| `detect_zip_ooxml_into` | 21088 | 21088 + 27568 | 27568 |
| `ZipArchive::get_metadata`（KindProbe 的文件读取器） | 26752 | 26752 + 26576 | 26576 |
| `detect_cfb_into` | 17024 | 17024 + 17504 | 17504 |

只在副本中改动 `src/detection/mod.rs`，两条路径共用同一个基于文件句柄的检测函数。保留普通文件检查、复合扩展名提示和文本阅读器已经打开的句柄。与接入后版本相比，`.text` 从 19660800 降至 19433472 字节，减少 **222 KiB**，抵消原代码段增量的 72.31%。整个 EXE 从 25824768 降至 25565696 字节，减少 **253 KiB**。相对接入前仍增加 102.5 KiB。此处为重新链接后的净差，包含内联、布局等连带变化，与符号分组估算的口径不同。

副本通过 103 组命令对照，逐项比较标准输出、标准错误和退出码。包括 39 个 `info` 样本、其中 28 个未知类型样本的自动模式和重定向 `view`，以及 8 个大小写不同的复合后缀样本。在私有控制台复测 28 个未知类型样本，11 个正常打开、16 个拒绝、1 个延迟解码报错，退出码与控制台模式恢复均符合预期。此项为 Windows 定位实验，未做全平台回归，未合入正式源码。

### 首屏分段计时

以接入后的 `afe57d1d` 为基准，仅在临时副本中加入 14 个 Windows `QueryPerformanceCounter` 时间点。父进程在调用 Python `Popen` 前记录起点，读到首行位置和样本可见标记时记录终点。子进程从进入 Rust `main` 开始记录，首次绘制后仍保留初值，退出时才写出计数器。父子进程使用同一计时源。首屏口径不含退出时间。

沿用下节的 HEVC 单份日志和三组合集。每个样本分别预热计时版和无计时点的映射版各一次，随后轮换样本和版本顺序，每版每个样本测 16 次。共 136 次启动，均在独立的 120 × 30 隐藏控制台显示首屏并正常退出。排除预热后，每版各 64 次。下表为计时版合并样本，中位数和 P95 分别计算，P95 取排序后第 61 个值。各阶段分位数不能直接相加。

| 阶段 | 中位数 ms | P95 ms |
| --- | ---: | ---: |
| 发起进程到 Rust `main` | 24.544 | 30.397 |
| 参数、路径解析、终端与文件检查、打开文件 | 0.297 | 0.400 |
| 已打开句柄上的格式分类 | 0.038 | 0.051 |
| 回到文件开头并采样判定文本 | 0.115 | 0.169 |
| 阅读器及终端初始化 | 1.930 | 2.519 |
| 启动工作线程到首帧准备好 | 0.499 | 0.781 |
| 首帧准备好到主线程取到帧 | 0.034 | 13.906 |
| 取到帧至外部观察到首屏 | 1.173 | 1.709 |
| 整体首屏 | 29.183 | 50.198 |

- 进程启动段含父进程创建开销、Windows 装载和 Rust 运行时初始化，无法据此逐项归因。逐次计算后，该段占首屏时间的比例中位数为 85.49%。分类与最多 64 KiB 的采样（另取 1 字节判断末尾）合计中位数 0.155 ms，占比中位数 0.50%。本组没有发现缩小采样窗口能明显改善首屏的证据。
- 计时版有 11 次首屏超过 40 ms，其中 9 次在首帧准备好后等待主线程取帧超过 10 ms。这里包含发送、通道等待和调度。[事件循环](src/backend/text_reader/mod.rs) 先尝试接收帧，没有可用帧时最多请求轮询输入 12 ms。这个时序值得单独验证，现有数据不能把等待全部归因于轮询。其余 2 次启动段分别为 36.39 和 49.93 ms。
- 同轮无计时点对照的首屏中位数为 30.08 ms，有 21 次超过 40 ms。113.01 MiB 合集的计时版与对照版中位数分别为 28.97 和 30.37 ms。外部测量与上轮均有波动，计时版的慢帧比例不能直接外推至正式版。部分标记在绘制调用返回前已经可见，最后一段直接以收到帧至外部可见计时。

## 2026-12-20 正式版文本阅读性能

在 Windows x64 上复测 `afe57d1d` 的 `toss view`。Rust 1.100.1，静态 CRT，使用 Windows CI 的全特性发布配置。主程序和独立示例分别用 `cargo build --release --locked --offline --all-features --bin toss` 与 `cargo build --release --locked --offline --example text_reader` 构建。样本来自本地已有 UTF-8 日志，测试前核对原文件和合集的 SHA-256。最大单份原始日志为 615531 字节。三个合集均来自同一批去重后的性能日志，分别取前 217、351 和全部 1577 份，保留完整文件边界，不重复扩充内容。

### 轮换文件大小复测

每份样本先预热一次，再轮换四份样本的启动顺序。每份测 12 次，各占每个启动位置 3 次。表中时间为中位数，括号内是最小值和最大值。工作集为每轮交互峰值的中位数和范围。索引完成时间从进程启动起算，搜索从输入查询到显示完整命中行数和首个命中位置。

| 样本 | 行数 | 命中行 | 首屏 ms | 索引完成 ms | 搜索 ms | 峰值工作集 MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HEVC 单份 0.59 MiB | 14657 | 1376 | 49.05（46.09–67.09） | 102.13 | 44.57 | 9.06（9.03–9.11） |
| 合集 32.02 MiB | 1042833 | 34341 | 50.47（44.24–79.11） | 102.66 | 62.24 | 9.07（9.03–9.17） |
| 合集 64.48 MiB | 1860211 | 119387 | 51.02（39.73–70.80） | 114.41 | 107.79 | 9.06（9.03–9.13） |
| 合集 113.01 MiB | 3286362 | 225271 | 49.17（47.23–70.32） | 134.96 | 156.30 | 9.07（9.05–9.15） |

完整合集首屏时的峰值工作集中位数为 8.77 MiB，索引完成时为 8.81 MiB，搜索和首尾跳转后为 9.07 MiB。峰值私有提交量中位数为 3.48 MiB，和工作集是两个不同的计数器。在这些样本中，首屏耗时和峰值工作集没有随文件大小明显增长，完整搜索耗时增加。稀疏索引仍随行数和长行分布增长。

### 与独立示例交替对照

先对上轮 7 份样本及两个中间合集进行对照。每份样本每个版本预热一次，随后交换两个程序的先后顺序，完整合集每版测 11 次，其余每版测 5 次。完整合集的中位数如下。

| 构建 | 首屏 ms | 索引完成 ms | 搜索 ms | 峰值工作集 MiB | 峰值私有提交 MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 正式版 | 34.21 | 121.02 | 167.07 | 9.09 | 3.48 |
| 同提交独立示例 | 18.01 | 100.88 | 167.21 | 6.54 | 2.38 |

首轮正式版的完整合集首屏为 30.76–50.29 ms，轮换复测为 47.23–70.32 ms。两轮启动耗时有波动，不能用其中一轮推断固定开销。正式版的启动路径包含主程序装载、参数处理、分类和采样，未逐项归因。

两轮共启动 172 次（含预热）。每次使用单独的 120 × 30 隐藏控制台，首屏从创建进程计到读到首行位置及日志可见标记。核对总行数、搜索结果、清除搜索、首尾跳转、退出码和终端模式恢复。峰值取退出前 Toss 进程的 `PeakWorkingSetSize` 和 `PeakPagefileUsage`，不含控制台宿主和测量脚本。上述为本地预热测试，未清空系统缓存，未覆盖冷启动、网络盘、持续写入或超过 100 MiB 的单份原始日志。

### Windows 主程序体积增量

分别从相邻提交导出构建输入，依次在同一个临时源码目录、同一目标目录以 `--release --locked --offline --all-features --bin toss` 构建。两个副本只调整本地依赖和原生构建缓存的路径，共用未变的第三方源码、原生库和锁文件。每版各构建一次，按未压缩 EXE 长度比较。

| 构建 | 字节 | SHA-256 |
| --- | ---: | --- |
| 同路径接入前 `7e811dc8` | 25460736 | `3ccf07de83cfd6cc6082b573bf6b7ea5933c5c66074af183f91c05f3ef0d3fc5` |
| 同路径接入后 `afe57d1d` | 25824768 | `5599a81be9139471253ecdb38ce69defbb9cd8845669a8dbd4eb93a4be56a3a7` |
| 工作区实测程序 `afe57d1d` | 25823744 | `917c8bb793fbba32211ed6ced3aa2ff93dfa08ff4206bdb197d4fd3025f62612` |

同路径增量为 **364032 字节（355.5 KiB，1.4298%）**。按 PE 节在磁盘上的大小，`.text` 增加 307 KiB，`.rdata` 增加 40.5 KiB，`.pdata` 增加 7.5 KiB，`.reloc` 增加 0.5 KiB。实际跑日志的工作区程序比同提交的临时副本小 1 KiB，差值落在 `.rdata`，未混用两个路径计算增量。工作区重新链接后的程序与实测程序等大，除 COFF 和调试目录时间戳、CodeView GUID 外逐字节相同。上轮临时试接入的 91.5 KiB 仅适用于当时的原型。完整接入与原型的代码和构建输入不同，尚未逐函数定位差额。

## 2026-12-20 显式交互式文本阅读

`text-reader` 已纳入 `full`，保留空默认特性集。仅当标准输入、输出均为终端且用户只给出一个普通的非符号链接 `.txt` 或 `.log` 时，显式 `view` 才尝试文本阅读。已支持的类型保留原分派。自动模式和 `info` 仍显示未知文件元数据。独立示例与正式版本共用[阅读器](src/backend/text_reader/mod.rs)，详见[使用说明](README.md#interactive-text-and-log-reading)。

- [分类](src/detection/mod.rs)、[采样](src/backend/text_reader/sample.rs)、索引、搜索与视口读取共用打开的文件。采样上限 64 KiB，另读 1 字节区分样本边界和文件末尾。UTF-8 或带 BOM 的 UTF-16 文本可进入阅读器。样本不能保证全文有效，纯可打印字节的二进制内容也可能通过。后续读取到无效编码时恢复终端并返回 6。
- [源文件检查](src/backend/text_reader/source.rs) 除长度和修改时间外，在 Linux 上比较设备与 inode，在 Windows 上比较卷序列号与文件索引。同长度、同修改时间的路径替换会暂停扫描，按 `r` 后重新分类和采样。保留长度与修改时间的原地改写仍可能漏检。
- Windows 最小构建测试通过 177 项，忽略 4 项。全特性运行主程序单元测试、`info`、`text_reader` 和同名示例，通过 290 项，忽略 4 项。全目标全特性严格 Clippy、格式检查均通过。独立隐藏控制台复测 `full` 发布版的 28 个未知类型样本，11 个正常阅读，16 个返回 3，1 个在采样后遇到无效编码返回 6。全部恢复控制台输入模式。
- WSL 分别启用 `text-reader` 和 `text-reader,content-detection`，上述测试目标每组通过 158 项，忽略 1 项。每组另测 18 次伪终端调用，覆盖搜索、替换、重载时拒绝 PDF、单端重定向、FIFO、符号链接和延迟解码错误。可用 `cargo test --locked --features text-reader --test text_reader terminal::` 单独复验[正常退出及错误退出后的终端恢复](tests/text_reader/terminal.rs)。

## 2026-12-20 Linux 命名管道回归

[文件分类](src/detection/mod.rs) 在按扩展名分派或读取文件头之前先检查目标是否为普通文件。此前最小构建会跳过这一步。在 WSL 中运行 `cargo test --locked --no-default-features --test info fifo_detection`，修复前自动模式访问无写入端的 FIFO 时阻塞，5 秒后由 `timeout` 终止，退出码为 124。

[Linux 回归测试](tests/info.rs) 使用 `mkfifo` 创建管道，每次调用单独限时 5 秒。修复后，管道本身及指向它的 `.log`、`.csv` 符号链接均通过检查。

- 自动模式和 `info` 返回 0，输出元数据，类型为 `unknown`。
- `view` 返回 3，标准输出为空。
- 指向普通 PNG 文件的 `.log` 链接仍由 `info` 识别为图片。

WSL 中分别验证最小构建、仅开启 `content-detection`、仅开启 `inspect` 以及同时开启两项特性的构建。每种配置下 `info`、`text_reader` 和 `detection::` 共通过 28 项，忽略 1 项手动测量。测试只覆盖检查时已存在的管道，未模拟检查与打开之间的文件替换。

## 2026-12-20 真实日志与文本阅读器接入评估

### 结论与范围

本次只在独立源码副本中试接入。优先考虑单文件、交互式 `toss view`，限定为现有分类器判定为 `unknown` 的普通 `.log`、`.txt` 文件。保留自动模式的元数据回退、`info` 的分类语义和重定向时的原有退出码。未将候选规则写入正式分派。

### 真实日志

在 Windows x64 私有隐藏控制台中对比独立示例与试接入版本。每份样本分别预热一次，交替顺序跑五轮，取中位数。首屏从创建进程计到读到文件开头的可见标记。搜索从输入查询开始计到显示完整命中行数及第一条结果位置。每轮还核对总行数、清除搜索、首尾跳转、正常退出和终端模式恢复。峰值为退出前进程的 `PeakWorkingSetSize`。搜索词从各文件已有文本选取，按区分大小写的字面匹配独立计算预期命中行数。

每组数据的左侧为独立示例，右侧为试接入版。

| 样本 | 行数 | 命中行 | 首屏 ms | 搜索 ms | 峰值 MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| HD | 15099 | 1466 | 18.83 / 30.73 | 45.44 / 44.82 | 6.43 / 9.03 |
| HEVC | 14657 | 1376 | 18.93 / 30.32 | 31.91 / 43.82 | 6.45 / 9.04 |
| 定位 | 507 | 271 | 20.08 / 31.29 | 23.97 / 30.41 | 6.29 / 8.86 |
| Cargo | 307 | 240 | 19.29 / 31.36 | 26.96 / 22.57 | 6.20 / 8.79 |
| WSL | 103 | 74 | 20.23 / 33.05 | 28.12 / 19.72 | 6.20 / 8.76 |
| 归档 | 461 | 247 | 18.93 / 31.32 | 30.16 / 23.65 | 6.30 / 8.88 |
| 合集 | 3286362 | 225271 | 18.20 / 43.31 | 167.14 / 171.56 | 6.49 / 9.09 |

前三份为播放器性能日志，后三份为 Windows 测试、WSL 构建和归档测试输出。合集来自项目已有的 HD、HEVC 和定位性能日志，按文件内容去重，去掉每份开头的 UTF-8 BOM，缺少末尾换行时补 LF。共 1577 份、118500889 字节、3286362 行。它是拼接负载，最大的独立原始日志为 615531 字节。所有样本均为本地 UTF-8 日志。生产环境的持续写入、网络盘、混合编码和巨型单份日志仍需单独验证。

合集首屏范围分别为 17.52–21.19 ms 和 29.01–52.28 ms，搜索范围为 156.52–183.39 ms 和 154.87–199.51 ms，峰值工作集范围为 6.45–6.58 MiB 和 9.05–9.14 MiB。索引完成时间中位数为 101.09 ms 和 141.79 ms，均从进程启动开始计时。首屏差异包含程序装载、参数处理、分类与额外探测，未分离各项开销。

### 识别边界和重定向

[候选规则及回归测试](tests/text_reader/boundary.rs)只用于实验。检查扩展名及普通文件属性后，读取开头 64 KiB，另读 1 字节判断是否到达末尾。按 BOM 识别 UTF-8/UTF-16，默认严格 UTF-8，允许样本边界截断多字节字符。拒绝空白、NUL 和不允许的控制符，允许换行、制表及日志常见的 ESC，显示时由阅读器转成不可执行的字符。GB18030 继续使用独立示例的显式选项。

对 39 个样本比较正式构建和试接入构建的 `info`，输出和退出码全部一致。11 个已分类样本包括目录、CSV/TSV、PDF、普通 ZIP、7z、图片、媒体和工作簿。这些样本只检查分类，不触发解压或图形窗口。另 28 个未知文件逐一对比自动模式及重定向的 `view`，标准输出、错误输出和退出码均一致。自动模式返回元数据和 0，重定向的 `view` 返回 3 且标准输出为空。

在私有控制台对 28 个未知文件实际执行试接入版的 `view`。11 个打开，16 个拒绝，1 个通过开头探测后在继续解码时失败。

- 拒绝的样本包括无扩展名、轮转后缀 `.log.1`、JSONL、空文件、无 BOM 的 UTF-16、GB18030 中文、控制字符、SQLite 和含 JAR 清单的 ZIP。该 ZIP 改名为 `.log` 时，完整构建报告未知，最小构建只读魔数并报告归档。
- 普通 UTF-8、BOM 标记的 UTF-16、含 ANSI 颜色序列的日志以及探测边界切开中文字符的样本可以打开。扫描范围外带 NUL 的样本和只有可打印字节的模拟载荷也被接受。另一个样本在 64 KiB 后含无效 UTF-8，实际解码时报错退出。

- 后缀和样本都不能保证全文有效。文本形态的二进制载荷可通过筛查，晚于探测窗口的坏字节也可能导致后续解码失败。正式接入前需要处理探测与打开之间的文件替换，避免重复按路径打开。
- 在 WSL 的私有目录中创建没有写入端的 FIFO 及其符号链接。最小构建的 `info`、`view` 直接访问和通过链接访问均达到 2 秒超时，外部 `timeout` 返回 124。开启 `content-detection` 后分别返回 0 和 3。[文件分类](src/detection/mod.rs) 的普通文件检查在评估时只在启用 `inspect` 或 `content-detection` 时生效。临时副本中仅移除这项条件编译后，两个构建的 8 次调用均按预期返回，未改正式源码。这个问题发生在进入文本探测之前。

### Windows 主程序体积

Rust 1.100.1，`x86_64-pc-windows-msvc`，静态 CRT，`cargo build --release --locked --offline --all-features --bin toss`。每版构建一次，使用同一个临时源码目录、目标目录与原项目的原生库缓存。前两版的正式源码、锁文件、构建脚本及第三方源码相同，比较的是加入独立示例前后的 Cargo 清单。试接入版只为显式交互 `view` 加入候选探测和终端阅读器，沿用已在依赖图里的 Ratatui。临时副本的编译器提示部分仅供测量的函数未使用，未作为发布构建验收。

| 构建 | 字节 | SHA-256 |
| --- | ---: | --- |
| 上轮清单 1a9e3ad0 | 25460736 | `5ec17b22d382faf20b540acfd7d4051f600ce4f6cb70d0e01533742f95997995` |
| 示例清单 0c39e3a9 | 25460736 | `1b2ee1e3296b94a7cea66e95c63c99bdd6da8c6011297de365cf572049b90389` |
| 临时接入 view | 25554432 | `1c2cb03b1ebf70a319abb297722ea47307a36762849edb39693ca5446c5267b7` |
| 工作区正式构建 0c39e3a9 | 25459712 | `95ae807f469348876364c87f376118411d741d7ca019d45264a432b12b597966` |
| 独立示例 | 707584 | `e1cab07a63a0df0434a496892852ed58b05696c9938925cce10a6bc063c08504` |

同路径比较，独立示例对主程序的体积增量为 0 字节，两次构建的文件哈希不同。试接入增加 93696 字节（91.5 KiB，0.368%），其中代码段增加 77824 字节。工作区与临时目录的对照构建相差 1024 字节，差异落在只读数据段，计算增量使用同路径对照。独立示例的可执行文件大小不能直接用作集成成本。

补测同路径对照与试接入版的重定向调用，预热 3 次后交替测 40 次。HEVC 日志的 `info` 中位数分别为 56.12 和 55.90 ms，范围为 50.67–82.18 和 49.52–78.67 ms。重定向 `view` 中位数分别为 58.20 和 56.91 ms，范围为 51.08–84.19 和 51.82–146.56 ms。输出和退出码一致，时间范围重叠。

Windows 最小和全特性各通过 12 项文本测试，WSL 最小构建通过 13 项，均另有 1 项手动测量入口。Windows 主项目全目标全特性严格 Clippy 和格式检查通过。

## 2026-12-19 独立终端文本阅读器

[开发示例](examples/text_reader.rs) 和 [按键说明](README.md#interactive-text-and-log-reading)。以 `1a9e3ad0` 为基线，Windows、Rust 1.100.1。使用 `cargo build --locked --offline --release --example text_reader --target-dir target/text-reader` 构建。每个样本单独启动隐藏控制台，先预热一次，再跑五轮取中位数。计时从启动进程到实际读到含标记的首屏，工作集取自阅读器进程。峰值截至最后一次交互，包含后台任务和终端绘制。与下节仅测文件读取的数字分开看。

| 合成样本 | 首屏 ms | 首屏工作集 MiB | 峰值工作集 MiB |
| --- | ---: | ---: | ---: |
| 512 MiB，4194304 行 | 22.6 | 6.18 | 6.54 |
| 约 128 MiB 的长行，随后 1 行 | 23.2 | 6.14 | 6.36 |
| 追加后再截断 | 28.0 | 6.11 | 6.19 |
| GB18030、UTF-16 LE / BE 小文件 | 22.1–28.2 | 6.10–6.11 | 6.11 |

- 大日志每行 128 字节。首屏后暂停和恢复索引，取消未命中的搜索，首尾往返，跳转第 99999 行，循环访问第 500 和第 200000 行的两条命中。长行样本的 `needleX` 从零基字节偏移 65532 开始，横跨 64 KiB 边界，验证按列跳转、左右滚动和搜索自动定位。
- 追加和截断后均验证变化提示和手动重载。无效 UTF-16 数据导致解码失败，Windows 和 WSL 均检查退出后终端模式和备用屏幕恢复。另检查非终端输入拒绝、WSL 伪终端搜索、控制序列不生效。
- `cargo test --locked --offline --test text_reader --example text_reader` 在 Windows 最小构建、全特性以及 WSL 最小构建各通过 7 项读取测试和 5 项[交互状态测试](src/backend/text_reader/tests.rs)，各忽略 1 项手动测量。Windows 最小构建完整测试 169 通过、4 忽略，全目标全特性严格 Clippy 和格式检查通过。

[工作线程](src/backend/text_reader/mod.rs) 交替推进视口、索引和搜索，共用同一文件句柄，每项每轮最多读取 64 KiB。输入队列和待绘帧均有上限。搜索保留前 4096 个命中行及首个命中的显示列。视口最多显示 256 行、1024 列，按字符估算终端宽度，复杂组合字符和表情的宽度可能与终端不同。文件变化依赖长度及修改时间，未提供不可变快照。当时的独立示例未改变正式文件分派。

## 2026-12-19 大文件文本阅读原型

[读取原型](src/backend/text_reader/scan.rs) 和 [测量入口](tests/text_reader.rs) 在此阶段仅编进测试。基线 `20b510b8`，复用锁文件里的 encoding_rs 0.8.35。没有新增文件识别、命令或终端界面。下文的首屏是从打开文件到取得至多 24 行或 16 KiB UTF-8 文本的时间，尚未计入终端排版和绘制。

Windows，Rust 1.100.1，release 构建。每个阶段在独立测试进程中运行，预热一次，交替正序和逆序执行五轮取中位数。峰值为测试进程的 `PeakWorkingSetSize`，包含测试框架。各阶段独立，不能相加当作完整阅读器的内存。时间在进程内测量，使用系统文件缓存。

| 合成样本 | 整文件取首屏 MiB | 分块取首屏 MiB | 逐行索引 MiB | 稀疏索引 MiB | 搜索 MiB | 搜索耗时 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| UTF-8 常规 128 MiB | 133.2 | 5.4 | 14.3 | 5.4 | 5.4 | 68 |
| UTF-8 常规 512 MiB | 未测 | 5.4 | 未测 | 5.3 | 5.4 | 277 |
| UTF-16 LE 32 MiB | 55.7 | 5.4 | 8.3 | 5.3 | 5.4 | 23 |
| UTF-16 BE 32 MiB | 55.7 | 5.4 | 8.3 | 5.3 | 5.4 | 19 |
| GB18030 32 MiB | 70.2 | 5.4 | 8.3 | 5.3 | 5.4 | 24 |
| 短行 32 MiB | 37.2 | 5.4 | 134.3 | 5.5 | 5.4 | 77 |
| 密集命中 28 MiB | 33.2 | 5.4 | 38.3 | 5.3 | 5.5 | 56 |
| 无换行单行 128 MiB | 133.2 | 5.4 | 5.3 | 5.4 | 5.5 | 52 |
| 首行 128 MiB，随后 31 个短行 | 133.2 | 5.4 | 5.4 | 5.3 | 5.4 | 53 |

常规日志每行 128 字节，以 CRLF 结尾，含中文和非 BMP 字符，每 4096 行出现一次“告警”。UTF-16 两种字节序均有 BOM，GB18030 显式指定。短行样本重复 `x\n`，密集命中样本重复 `告警\n`。单行样本不含换行，关键字从第 65533 字节偏移处开始，跨越 64 KiB 块边界，每 MiB 重复一次。同一行只计一次。

- 128 MiB 常规日志，整文件解码后取首屏用时 62.2 ms，按 64 KiB 分块读取用时 0.15 ms。512 MiB 日志有 4194304 行，首屏同样约 0.15 ms。搜索保留前 4096 个命中行号，继续扫描并计数。密集命中样本匹配 4194304 行，结果列表占 32 KiB。
- 32 MiB 短行样本有 16777216 行。逐行保存偏移占 128 MiB，每 1024 行记录一次只需 128 KiB。稀疏索引容量仍随行数增长。
- 若距上个索引位置已达 1 MiB，在遇到的下一个行首额外记录行号和字节偏移。128 MiB 首行后接 31 个短行时，索引容量从 32 增至 96 字节，32 次跳转的平均单次耗时从 36.84 降至 0.024 ms。该策略不支持直接跳到超长行内部。
- 512 MiB 常规日志的稀疏索引占 32 KiB，索引建好后平均每次跳转约 0.12 ms。两次独立测量中，加入上述额外定位逻辑前后，完整建索引用时分别为 288 和 392 ms。未隔离编译布局和系统负载的影响。首屏应独立于索引构建，后者需要能暂停和取消。

原型按打开时的文件长度读取。只识别 LF 和 CRLF，裸 CR 不换行。开头的 BOM 决定编码，无 BOM 时默认按 UTF-8 严格解码，可显式选 GB18030。首屏不会验证未读内容，按原始字节建索引也不等同于全文编码校验。固定文件长度无法防止原地改写。正式接入前还需处理文件变化、终端控制字符、超长行定位和交互取消。

### 复测

用 `cargo test --locked --offline --test text_reader` 跑正确性检查。在 PowerShell 临时会话中，用本地日志的实际路径替换示例路径，单独运行一个测量阶段。

```powershell
$env:TOSS_PROBE_FILE = 'C:\logs\sample.log'
$env:TOSS_PROBE_PHASE = 'preview'
cargo test --locked --offline --release --test text_reader -- --ignored --exact measure_log --nocapture
```

`preview` 分块读首屏，`whole` 整文件解码后取首屏，`dense` 和 `sparse` 分别每行和每 1024 行保存一个 64 位偏移（长间隔另加定位点），`search` 按块搜索“告警”，`jump` 建稀疏索引后跳到 32 个均匀分布的行号。只有在文件可完整装入内存时才运行 `whole`。无 BOM 的 GB18030 样本另设 `$env:TOSS_PROBE_GB18030 = '1'`。

`probe` 行依次输出阶段、计数、主要结果容器的容量（字节）和阶段耗时（微秒）。计数分别为首屏字节数、行数、命中行数或跳转读取的总字节数。额外的 `jumps` 行是 32 次跳转合计耗时（微秒），不含建索引。测工作集时直接运行 Cargo 输出的测试可执行文件，使用同样的测试参数，读取子进程峰值，排除编译器和 Cargo。

## 2026-12-19 Excel 原色与切表内存

以 `d8feb060` 为基线，Windows、Rust 1.100.1，两版均用 `cargo build --offline --locked --release --features spreadsheet` 构建。合成 XLSX 含两张 50000 行 × 12 列的工作表，红色与绿色字体逐格交替，两表顺序相反。每张表的 A2 使用不同文本标记，其余为数字。各路径在独立隐藏控制台各预热一次，再交替运行五轮取中位数。

| 操作 | 峰值工作集 MiB | 当前工作集 MiB | 操作耗时 ms |
| --- | ---: | ---: | ---: |
| 首次按 T 开原色 | 57.0 → 33.8 | 48.5 → 33.8 | 249 → 164 |
| 原色下切到第二张表 | 88.2 → 34.0 | 48.9 → 34.0 | 402 → 322 |
| 从未开原色，直接切到第二张表 | 50.0 → 31.5 | 31.9 → 31.5 | 311 → 311 |
| 开关一次原色，再以黑白切表 | 88.3 → 33.8 | 48.9 → 31.7 | 419 → 360 |
| 在上一行的新表上重新开原色 | 88.3 → 34.0 | 48.9 → 34.0 | 3 → 169 |

耗时从发键到控制台出现预期工作表标记和模式提示。35 ms 后读取当前工作集及进程启动至该步的累计峰值 `PeakWorkingSetSize`。每条路径均再切回第一张表，13 个阶段的控制台文字和颜色属性与基线一致。峰值包含文件快照、解析和显示，具体收益随表大小和样式分布变化。

[颜色索引](third_party/toss-sheet/src/xlsx_stream.rs) 复用值和公式的分块行索引，保留非默认颜色的样式编号，带样式的空白格不扩大数据范围。[交互切表](third_party/toss-sheet/src/tui.rs) 先释放旧表及其样式索引，成功后重置光标和搜索。黑白切表跳过目标表的颜色收集，因此之后首次按 T 会有额外耗时。同表反复切换仍复用缓存。

[回归测试](third_party/toss-sheet/src/color_ui_tests.rs) 覆盖切表失败后的光标、列宽、搜索、数值格式和原色缓存。另用 colors.xlsx 的临时副本在第二张表的 XFD1048576 加入数字，首屏后移除副本，再开启原色并切表。目标表超出 400 万格矩形限制后，从内存快照恢复原表，画面和报错均与基线一致。

Windows 和 WSL 各通过 112 项库测试和 14 项表格 CLI 测试。主项目与表格库的严格 Clippy 通过。282 组 CLI 结果和六份合成表的 CSV、JSON 导出与基线一致。另核对 15 份公开 Excel 样本、28 份参考 JSON，全部匹配。

## 2026-12-19 XLSX 解析内存

以 `c053f673` 为基线，两版均用 Windows、Rust 1.100.1 和 `cargo build --offline --locked --release --features spreadsheet` 构建。各预热一次，再交替运行五轮取中位数。在独立隐藏控制台看到首行标记时读取工作集和耗时。大表用 Ctrl+End、Ctrl+Home 往返首尾，稀疏宽表还在末行切换到最右列并返回。峰值为进程从启动到这些操作结束时的 `PeakWorkingSetSize`，包含解析和显示。小表只测首屏。

| XLSX 样本 | 首屏工作集 MiB | 峰值工作集 MiB | 首屏耗时 ms |
| --- | ---: | ---: | ---: |
| 10 万行 × 12 列 | 54.9 → 55.0 | 99.9 → 55.1 | 747.9 → 721.4 |
| 400 行 × 4096 列稀疏表 | 57.3 → 7.2 | 58.1 → 8.1 | 37.8 → 25.4 |
| 同尺寸，B2 和 FAN401 含公式及缓存 | 94.8 → 7.2 | 95.4 → 7.8 | 40.7 → 24.0 |
| 16384 次引用同一段 4 KiB 文本 | 74.1 → 7.5 | 74.1 → 7.6 | 49.2 → 29.3 |
| 10 万条数字和相邻公式 | 18.3 → 17.6 | 21.3 → 17.6 | 163.0 → 158.7 |
| 10 万个不同的短文本标签 | 19.4 → 19.7 | 22.5 → 19.8 | 132.6 → 136.5 |
| 单列 10 万个数字 | 10.6 → 10.6 | 13.7 → 10.7 | 83.3 → 84.4 |
| basic.xlsx | 7.0 → 7.0 | 7.0 → 7.0 | 18.7 → 18.8 |

[解析器](third_party/toss-sheet/src/xlsx_stream.rs) 仍用 Calamine 读取值和公式，按二者合并后的矩形检查 400 万单元格上限。两者各自按 4096 项分块，列范围相同的相邻行共用索引。工作簿共享字符串表中，长度至少 64 字节的文本按引用复用，索引达到 4096 项后不再加入新的短文本。上述阈值只影响内部存储。密集表的收益主要在加载峰值，解析后的数据仍保留在内存中。

[索引测试](third_party/toss-sheet/src/xlsx_stream/rows.rs) 覆盖跨块访问、坐标偏移、行列间隙、乱序和重叠范围。相同坐标多次出现时，值和公式各自保留最后一条非空记录。[工作簿测试](third_party/toss-sheet/src/xlsx_stream.rs) 还验证释放读取器后仍可访问共用的文本，以及无缓存的远端公式也会扩大工作表边界。

Windows 与 WSL 各通过 110 项表格库测试和 14 项 CLI 测试。独立控制台 26 个画面的文字、282 组原有命令行结果、16 份随机生成的工作表在两种表头模式下的 CSV 和 JSON 共 64 组输出均与基线一致。另核对 15 份公开 Excel 样本及 28 份参考 JSON，全部匹配。四组大表分别导出 CSV 和 JSON，五轮逐组核对 SHA-256。10 万行 × 12 列的 JSON 导出峰值工作集从 99.9 降至 54.2 MiB。以上测量不包含手动开启工作簿配色后的额外样式索引。

## 2026-12-19 CSV 和 TSV 解析内存

以 `1e751733` 为基线，沿用下节的 Windows 构建与独立控制台测量方法。两版各预热一次，再交替运行五轮取中位数。峰值为从启动到首尾跳转完成的进程峰值工作集，包含解析和显示。小 CSV 只测到首屏。长文本样本额外交替复测 15 轮，表中采用复测中位数。

| 输入（数据行 × 列） | 峰值工作集 MiB | 首屏耗时 ms |
| --- | ---: | ---: |
| UTF-8 CSV 100000 × 12 | 109.8 → 24.6 | 113.5 → 48.4 |
| UTF-16LE CSV 100000 × 12 | 109.8 → 24.6 | 118.6 → 63.5 |
| 密集 CSV 1000 × 1200 | 106.8 → 15.0 | 105.9 → 31.8 |
| 稀疏 CSV 400 × 4096 | 57.6 → 7.5 | 40.4 → 28.3 |
| 稀疏 CSV 1500 × 1280 | 66.0 → 7.4 | 38.0 → 22.9 |
| 小 CSV | 6.5 → 6.5 | 18.2 → 18.0 |
| 长文本 CSV，约 36 MiB | 44.3 → 43.9 | 75.4 → 76.9 |
| 对照 XLSX 100000 × 12 | 99.9 → 100.0 | 738.6 → 757.8 |

长文本样本在首尾标记之间有 9216 条记录，每条第二个字段含 4096 个 ASCII 字符。试验中将所有文本拼进一个可增长字符串时，峰值升到 70.2 MiB。最终按记录保存解码后的文本，用 32 位字节偏移定位字段。短行省去缺列存储。输入和解码字节、字段长度、记录数及矩形面积限制不变。所有记录仍保存在内存中。

另对比七组样本的 31 个控制台画面，文字一致。密集、稀疏、UTF-8、UTF-16LE 和 20 万行缺列 CSV 分别导出 CSV 与 JSON，十组输出逐轮核对 SHA-256。10 万行 UTF-8 CSV 导出 JSON 的峰值从 109.8 降到 24.7 MiB。[解析测试](third_party/toss-sheet/src/csv_input.rs) 覆盖末行变宽、空行预算和多字节字段。[命令行测试](tests/spreadsheet.rs) 验证空字符串和缺列分别保留为 `""` 和 `null`。

对比 282 组现有命令行样本、69 组编码和边界用例、2 组字节超限用例，标准输出、标准错误和退出码均与基线一致。原始文件超过 64 MiB 或 UTF-16LE 转为 UTF-8 后超过 64 MiB 时，退出码均为 6，标准输出为空。

## 2026-12-19 表格交互查看内存

以 `05575ecd` 为基线，Windows 上用 Rust 1.100.1、`cargo build --release --offline --locked --features spreadsheet` 构建两版。每组先各预热一次，再交替测五轮，取中位数。在预先创建的独立隐藏控制台启动 Toss，读到第一行标记时记录耗时和工作集。用 Ctrl+End 和 Ctrl+Home 往返首尾，宽表在末行另用 End 和 Home 往返首末列，核对标记并读取进程自启动以来的峰值工作集。小 CSV 只测首屏。每次退出均检查返回码和控制台输入模式恢复。

| 输入（数据行 × 列） | 首屏工作集 MiB | 进程峰值 MiB | 首屏耗时 ms |
| --- | ---: | ---: | ---: |
| 稀疏 CSV 400 × 4096 | 145.4 → 57.1 | 145.5 → 57.6 | 69.7 → 36.9 |
| 稀疏 XLSX 400 × 4096 | 95.6 → 57.3 | 144.3 → 58.0 | 74.1 → 37.2 |
| 稀疏 CSV 1500 × 1280 | 79.6 → 65.4 | 83.4 → 66.0 | 42.4 → 40.1 |
| 密集 CSV 1000 × 1200 | 79.1 → 62.5 | 106.9 → 106.8 | 107.9 → 96.7 |
| CSV 100000 × 12 | 65.1 → 64.9 | 109.8 → 109.8 | 111.2 → 106.7 |
| XLSX 100000 × 12 | 55.1 → 54.9 | 100.0 → 99.9 | 734.6 → 745.0 |
| 小 CSV | 6.5 → 6.4 | 6.6 → 6.5 | 17.9 → 18.8 |

稀疏样本只在首列填数据，表头和末行延伸到最后一列。密集样本填满每行。宽表受益于取消整表复制和 200 行全列缓存。窄长表和密集 CSV 在打开阶段就已接近峰值，解析范围仍驻留在内存中。耗时包含进程启动，未测冷盘或创建终端的时间。

另对比首屏、翻页和首尾跳转共 35 个控制台画面的文字，七组样本全部一致。沿用逐行导出的 282 组命令行对照，标准输出、标准错误和退出码一致。[交互测试](third_party/toss-sheet/src/tui.rs) 覆盖偏移工作表跨屏搜索、列宽采样边界、公式缓存和整行复制文本。复制用例只验证生成的文本，未写系统剪贴板。

## 2026-12-19 表格逐行导出

Windows 上以 `7c2dcc71` 为基线，两个版本均用 Rust 1.100.1 和 `cargo build --release --locked --offline --features spreadsheet` 构建。每组各预热一次，再交替运行五轮 `toss view 文件 --format csv`，取中位数。用 Windows 的 `PeakWorkingSetSize` 每 2 ms 采样进程峰值工作集，耗时包含启动、解析和管道输出。前三组各有 10 万行数据、12 列和一行表头。最后一组的表头有 10 列，之后 199,999 行各只有一个 `x`。

| 输入 | 峰值工作集（MiB） | 导出 CSV 耗时（ms） |
| --- | ---: | ---: |
| UTF-8 CSV | 157.8 → 109.8 | 366 → 197 |
| UTF-16LE CSV | 157.8 → 109.8 | 408 → 234 |
| XLSX | 132.3 → 99.9 | 1032 → 1007 |
| 缺列 CSV | 195.5 → 77.5 | 249 → 111 |

相同四组用 `--format json` 复测，峰值分别减少约 48、48、32、118 MiB。四组大表的两种输出及两组小表的 CSV 输出均逐轮核对 SHA-256。另对 [47 个样本](third_party/toss-sheet/tests/fixtures) 组合默认重定向、CSV、JSON 和两种表头模式，282 组标准输出、标准错误和退出码均与基线一致，其中 96 组返回错误码 6。

[库回归](third_party/toss-sheet/src/repair_tests.rs) 逐字节比较逐行导出与整表导出，覆盖坐标偏移、空表、缓存空字符串、换行、日期、数值精度和 UTF-16，另模拟短写和刷新失败。解析阶段仍保留工作表范围，以上数据仅适用于本机导出场景。交互首屏和滚动内存需单独测量。

## 2026-12-19 Excel 公式结果提示

在 [表格终端测试](third_party/toss-sheet/src/tui.rs)中用 Ratatui TestBackend 渲染 80×24 画面。对 [缓存样本](third_party/toss-sheet/tests/fixtures/explicit-empty-formula-cache.xlsx) 分别使用整表加载和按行缓存。选中 B2 时状态栏和 Enter 详情应显示 `No cached result`，下移至 B3 时显示 `Cached empty string`，两个详情均保留公式。另用 basic.xlsx 验证 D2 仍显示结果 84，D3 普通空白格没有公式提示。

```powershell
cargo test --locked --offline --manifest-path third_party/toss-sheet/Cargo.toml --target-dir target --lib formula_cache_notes
cargo test --locked --offline --features spreadsheet --test spreadsheet empty_and_missing_formula_caches
```

Windows 下对照原发布版和本次调试版，缓存样本的 JSON 和 CSV 分别逐字节一致。B2 和 B3 在 JSON 中仍为 `null` 和 `""`，在 CSV 中均为空字段。提示仅说明读取到的缓存状态，无法判断 Excel 上次何时计算公式。

## 2026-12-19 XLSX 文本换行

在 `1dd672c7` 加本地排版改动的基础上复现。公开样本 `encoded_entities.xlsx` 的 A2 指向共享字符串 `<t>&#xA;</t>`。Calamine 0.39.0 将字符引用解码为换行，随后在没有 `xml:space="preserve"` 时裁掉首尾回车和换行。修复后仅裁剪首尾空格和制表符，显式保留空白的处理不变。

```powershell
cargo test --locked --offline --features spreadsheet --test spreadsheet
cargo test --locked --offline --manifest-path third_party/toss-sheet/Cargo.toml --target-dir target --lib
```

- [CLI 测试](tests/spreadsheet.rs)读取 [Toss 合成样本](third_party/toss-sheet/tests/fixtures/text-line-breaks.xlsx)。A 列为共享字符串，B 列为相同内容的内联字符串。对照 JSON 值和 CSV 字节，覆盖数字字符引用、字面换行、首尾换行、独立富文本片段、默认裁剪、显式保留空白、空字符串和 Excel 转义。
- Windows 全特性和 WSL 的 `portable,spreadsheet` 各通过 13 项表格 CLI 测试，两端各通过 97 项表格库测试。Windows 另通过根包全特性全目标严格 Clippy 和全仓格式检查。已用校验过 SHA256 的 Calamine 0.39.0 发布包验证 [补丁](third_party/calamine/toss.patch)正反向应用后的文件均逐字节匹配。
- 15 份公开 Excel 样本的 28 份 JSON 与早期参考输出一致。与修复前的发布版比较，仅上述 A2 从空字符串变为一个换行，CSV 导出后重新解析也保留换行。37 份公开 CSV 的 JSON 输出均与旧版一致，包括原来宽松接受的 7 份和上游参考存在差异的 1 份。

## 2026-12-19 doxx 图片预算测试

[同一份测试](third_party/doxx/tests/regression_image_budget.rs)由 doxx 独立编译时位于 Rust 2021 测试 crate 根部，由 [Toss Word](tests/word.rs) 引入时属于 Rust 2024 子模块。过去只有后者能编译。修复保留前景色和背景色的判断、原有亮度阈值及超大 PNG 的 IHDR 校验值，不改阅读器、依赖或 edition。

```powershell
cargo test --manifest-path third_party/doxx/Cargo.toml --locked --offline --target-dir target --test regression_image_budget
cargo test --locked --offline --all-features --test word regression_image_budget::
```

Windows 用上述两个入口，WSL Linux 将第二条的 `--all-features` 换成 `--features portable,word`。Rust 1.100.1 下四次均通过相同的 20 项测试。Windows 另跑 doxx 独立全套 66 项和 Toss Word 全套 70 项，全部通过。根包严格 Clippy、根包和 toss-sheet 格式检查通过。`cargo fmt --all -- --check` 仍报告 calamine 和 doxx 的排版差异。Linux CI 新增独立入口，根包全功能测试继续覆盖子模块入口。

## 2026-12-19 MSI 缓存兼容与代码页回归

基线为 `f09d18a7` 加本地兼容修复，Rust 1.100.1。Windows 全功能 442 项通过、6 项忽略，最小构建 157 项通过、3 项忽略。沿用下方 MSI 元数据定向命令，Windows 159 项和 WSL Linux 152 项通过。根包格式、Windows 全功能全目标和两端定向严格 Clippy 通过。

- 将本机两个安装缓存的抽样扩至全部 395 个 MSI。按下方只读查询方法逐项对照，原版漏识别 3 个，改动后 Windows 和 Linux 各有 3,160 个字段一致。按 [Microsoft 的代码页查询方法](https://learn.microsoft.com/en-us/windows/win32/msi/determining-an-installation-database-s-code-page)导出 `_ForceCodepage`，其中 219 个为 65001，142 个为 1252，32 个为 0，2 个为 936。仅 4 个包的 ProductLanguage 为 2052，含非 ASCII 字符的产品名、厂商字段各 1 个。样本集中在同一台机器，其他语种主要靠合成测试。
- Windows 调试版显式验签覆盖全部 395 个包，392 个离线通过，3 个未找到内嵌签名流，全部元数据与普通模式一致。全功能发布版 25,438,720 字节，较上版增加 15 KiB。发布版复验全部元数据、下节 61 个包的签名、3 个此前漏识别包的签名及 PE 回归。
- Visual C++ 2005 Redistributable (x64) 和 JetBrains ETW Host Service (x64) 的复合文件目录树有相邻红节点。Pandoc 3.8.3 的 MiniFAT 在根迷你流之后多一个链尾标记。3 个包均通过 Windows 离线验签。分别在临时副本上改动产品名的一个字节后，仍能读出新名称，验签均返回摘要不匹配 `0x80096010`。
- [兼容路径](src/backend/msi/compat.rs)仅在首次严格打开报数据无效时启用。只处理 FAT 扇区全列在头部且目录不超过 256 KiB 的文件。第二次严格打开时，在内存中将目录红节点视为黑色，单扇区 MiniFAT 可忽略紧邻根迷你流的一个多余链尾标记。两次打开与预检共用读取和定位预算，传给 WinTrust 的仍是原文件句柄。
- [CLI 夹具](tests/msi_info.rs)覆盖这两种异常，叠加目录环、MiniFAT 链长不符、越界指向或多余尾项时仍回退基础报告。产品名称覆盖 936、950、932、949、1251 和中性代码页。截断的多字节字符和未知代码页上的非 ASCII 数据仅影响相应字段。

## 2026-12-19 MSI 包内嵌签名与合并模块识别

基线为 `293f9a19` 加本地改动，Rust 1.100.1。Windows 全功能 439 项通过、6 项忽略，最小构建 157 项通过、3 项忽略。沿用下节的定向命令，Windows 156 项、WSL Linux 149 项通过。根包格式检查、Windows 全功能全目标和两端定向严格 Clippy 通过。

```powershell
.\target\release\toss.exe info --verify-signature .\package.msi "$env:WINDIR\System32\cmd.exe"
```

- 对已识别的 MSI，只在显式验签时检查根存储的签名流。通过 [WINTRUST_FILE_INFO](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/ns-wintrust-wintrust_file_info) 传入原只读句柄，并用 `pgKnownSubject` 指定 Windows Installer 签名提供程序。WinVerifyTrust 设置为无界面、仅使用缓存、不查吊销，仅返回 0 时认可包签名。未检查[外置 CAB](https://learn.microsoft.com/en-us/windows/win32/msi/digital-signatures-and-external-cabinet-files)、变换文件、安装后的内容或 MSI 系统目录签名。系统验签不受元数据读取预算约束，未做网络抓包。
- 上轮 60 个安装包加 1 个含合并模块的 253,034,496 字节安装包，61 份均在本机离线策略下通过。普通 info 不展示验签字段。两种模式的 488 个元数据值均与 Windows Installer 只读查询一致。WSL 对合并模块样本和 .NET Host 样本均显示需要 Windows 验签。
- 在 3 份签名包临时副本上使用含中文和空格的 .bin 路径，改名后仍通过。各自改动 ProductName 的一个字节，确认元数据反映改动且验签均返回摘要不匹配 `0x80096010`。验签未修改副本。正常 MSI、仅目录签名的 PE、改动 MSI、正常 MSI 混合批量输出保持输入顺序，失败不影响后续报告。
- [合成夹具](tests/msi_info.rs)覆盖无签名流、空流、仅扩展流、伪造内容和独立合并模块。原先一律排除有 ModuleSignature 表的文件会漏掉合并过模块的 MSI。按 [Microsoft 合并模块数据库说明](https://learn.microsoft.com/en-us/windows/win32/msi/merge-module-database) 区分是否同时具备 Feature 表，仍要求产品属性和产品代码。

## 2026-12-19 MSI 元数据检查

基线为 `2e5f4d45` 加本地 MSI 改动，Rust 1.100.1。Windows 全功能 437 项通过、6 项忽略，最小构建 157 项通过、3 项忽略。Windows 定向 154 项、WSL Ubuntu 26.04 定向 147 项通过。根包格式、Windows 全功能全目标和 WSL 定向严格 Clippy 通过。

```powershell
cargo test --locked --offline --features inspect --bin toss --test info --test pe_info --test msi_info
cargo test --locked --offline --no-default-features --features portable,inspect --bin toss --test info --test pe_info --test msi_info
```

- 从本机 Package Cache 和 Windows Installer 缓存按大小各取 30 个 MSI，范围 49,152 至 258,998,272 字节。独立对照程序用 [MsiOpenDatabaseW](https://learn.microsoft.com/en-us/windows/win32/api/msiquery/nf-msiquery-msiopendatabasew) 以只读方式打开，查询 Property 表中的 ProductName、ProductVersion、Manufacturer、ProductLanguage、ProductCode、UpgradeCode，并用摘要属性 7、9 核对 Template 和 Package code。Windows 和 WSL 的 Toss 各有 480 个字段一致。样本来自同一台开发机，不能代表所有厂商的安装包。
- 临时副本改为带中文和空格的 .bin 文件名后仍按内容识别。加 `--verify-signature` 保留元数据并提示仅支持 PE，检查前后副本字节和所在目录内容不变。将副本扩至 512 MiB 加 1 字节，或单独破坏目录位置、扇区大小和 MiniFAT 数量，均回退到基础报告。
- [合成 CLI 夹具](tests/msi_info.rs)覆盖 CFB v3/v4、两字节与三字节字符串索引、Windows-1252、UTF-8、控制符、属性白名单、损坏摘要、无效索引、重复键和预算限制。补丁、合并模块、补丁创建数据库和其他复合文件使用不同的类标识或表名模拟。测试不包含安装、修复、转换应用和 MSI 签名验证。

## 2026-12-19 Windows PE 系统目录签名

基线为 `4706ca18` 加本地 Catalog 改动，Rust 1.100.1。Windows 全功能测试 431 项通过、6 项忽略，最小构建 156 项通过、3 项忽略。下列定向测试在 Windows 通过 148 项，WSL Ubuntu 26.04 改用 `--no-default-features --features portable,inspect` 通过 141 项。根包格式检查、Windows 全功能全目标和 WSL 定向严格 Clippy 通过。

```powershell
cargo test --locked --offline --features inspect --bin toss --test info --test pe_info
.\target\debug\toss.exe info --verify-signature "$env:WINDIR\System32\cmd.exe" "$env:WINDIR\System32\version.dll" "$PSHOME\pwsh.exe"
```

- 本机 System32 下的 cmd.exe、notepad.exe、where.exe、whoami.exe 均无内嵌证书表，目录验签通过。kernel32.dll、ntdll.dll、version.dll、shell32.dll 和 drivers/disk.sys 两项均通过。PowerShell 7 的 pwsh.exe 仅内嵌通过，本地构建的 toss.exe 两项均未找到。普通 `info` 不输出验签字段。将这 11 个输入在同一进程重复 4 遍，结果一致。
- 取 cmd.exe、version.dll 和 pwsh.exe 的临时副本，改为带中文和空格的 .bin 文件名，结果保持不变。把每个副本的 COFF 时间戳首字节异或 1，三者均无匹配目录，后两者内嵌验签返回摘要不匹配 `0x80096010`。验签前后副本字节一致。WSL 检查原始 cmd.exe 和 version.dll 时，目录字段均明确提示需要 Windows。
- Windows 单元测试保留系统目录上下文和文件哈希计算，模拟目录枚举与信任策略，覆盖候选全部被拒、第二个候选通过、SHA-1 回退、数据库错误和枚举上限。真实样本只命中 SHA-256 目录。合成 CLI 夹具另覆盖无证书表、表损坏、无效内嵌签名和非 PE 输入。

结果取决于本机目录和信任库。目录命中后还需 WinVerifyTrust 验证该成员通过。未查询证书吊销，未做网络抓包、干净断网系统或真实 SHA-1 目录验收。报告成功的退出码不能用来判断文件是否可信。

## 2026-12-18 PE 内嵌签名离线检查

基线为 `afbda828` 加本地验签改动。Windows 根包全功能 426 项通过、6 项忽略，最小构建 156 项通过、3 项忽略。下列定向测试在 Windows 通过 143 项，WSL 改用 `--no-default-features --features portable,inspect` 通过 141 项。Windows 多出的两项检查 WinTrust 调用参数和返回值映射。

```powershell
cargo test --locked --offline --features inspect --bin toss --test info --test pe_info
.\target\debug\toss.exe info --verify-signature "$PSHOME\pwsh.exe" "$env:WINDIR\System32\version.dll"
```

- 合成夹具覆盖无证书表、越界证书表、结构完整但没有真实签名的证书记录，以及无法识别为 PE 的文件。即使证书表存在，也不能据此显示验签通过。普通 `info` 仍只报告表状态。
- 本机 PowerShell 7 的 pwsh.exe、System.Management.Automation.dll 及 System32、SysWOW64 两套 version.dll 和 shell32.dll 均通过本机离线策略。另取 pwsh.exe 临时副本，使用含中文和空格的 .bin 路径，结果不变。仅将副本的 COFF 时间戳首字节（PE 签名起点加 8）异或 1，再检查时返回摘要不匹配 `0x80096010`，检查前后副本字节一致。全程未运行被检查文件。
- 相同的 System32/version.dll 在 WSL 显示证书表存在、内嵌签名需要 Windows 验证。两端均标明未查系统目录签名。

这些结果依赖本机信任库。离线约束由 WinTrust 的仅缓存检索参数和单元测试核对，未做网络抓包。未检查证书吊销、系统目录签名或每一份嵌套签名。签名验证失败时仍能正常生成报告，不能用命令退出码判断签名有效性。

## 2026-12-18 发布工具与便携媒体专项

- Windows 离线运行 `pwsh -NoProfile -File scripts/Test-ReleasePackage.ps1 -Mode SelfTest`，31 项通过，无跳过。Quick 和 Full 均拒绝缺少 `toss-sheet/LICENSE-MIT` 的旧草稿，也能发现副本与源码哈希不符。
- 在 `7d707cfe` 加当时工作区改动上运行 `-Mode Smoke -AllowDirty`，全功能离线发布构建与 Full 验包通过。独立比对 10 份许可文件，工作区、源码 ZIP 和包内副本逐字节一致。这份本地草稿早于后续文档整理，未发布。
- Ubuntu 26.04 WSL，Rust 1.100.1，设置 `TOSS_FFMPEG_NO_ASM=1`，执行 `cargo test --bin toss --locked --offline --no-default-features --features portable,media platform::portable::media::`，26 项通过，无跳过。覆盖画面尺寸校验及切换宽高比时的边距重绘，未测试真实图形窗口和音频设备。

## 2026-12-14 本地审查整改验收

基线为 `e9b66409` 加本轮整改和当时工作区已有的便携媒体绘制改动。使用 Rust 1.100.1 和锁定的离线依赖。下表仅记录开发版测试。

| 范围 | 结果 |
|---|---|
| Windows 全功能 | 17 个目标，361 项通过、5 项默认跳过。另行执行这 5 项均通过，包括文件符号链接、HEVC 软件窗口、媒体播放链、音频自然结束和变异测试。音频仅核对退出状态。 |
| Windows 无默认特性 | 147 项通过、3 项默认跳过。关闭 archive 时 list 返回退出码 3。 |
| Windows 变异测试 | `TOSS_FUZZ_SEED=20261214`，`TOSS_FUZZ_ITERS=40`，调试构建完成 120 次执行。 |
| 便携后端 | Ubuntu 26.04 WSL 专项 45 项通过。Linux 原生文件系统上的全功能回归 369 项通过、3 项默认跳过。 |
| 表格与打包 | toss-sheet 单元测试 92 项通过。PowerShell 宿主离线 SelfTest 29 项通过，含版本化文件名、旧草稿兼容及新鲜度检查。 |
| 静态检查 | 主项目和 toss-sheet 的格式检查通过。Windows 全功能、无默认特性、独立 toss-sheet 及 Linux 全功能的全目标 Clippy 均通过 `-D warnings`。 |

双端用 JPEG 夹具核对 8 种方向和无效标签。只读列表覆盖 ZIP、7z、RAR4、RAR5、Unicode、路径穿越、符号链接和控制字符。归档预检以零时限模拟估算中断。7z 父句柄测试在目录重命名后检查读取来源和长度校验。

WSL 的 Windows 挂载盘上，首次全功能单元测试 225 项通过、2 项失败。空目录复现了 `renameat2(RENAME_NOREPLACE)` 返回 EINVAL 和持有子目录句柄时重命名父目录返回 EACCES。相同操作在 Linux 的 `/tmp` 成功。完整复跑使用临时 Linux 文件系统中的当前源码及测试，沿用仓库的第三方库和原生缓存，未禁用断言或放宽拒绝覆盖策略。

尚未核验干净 Windows 的 Explorer 拖放、主观声音和画面体验、实际 4K/8K 吞吐、峰值驻留内存及完整发布包。兼容 8K 尺寸的预算测试不代表实时播放能力。

## v0.1.2 发布验收

该版本的 Windows x64 和 Linux x86_64 产物均来自 `2982e27c`。

| 环境 | 已核实的范围 |
|---|---|
| GitHub Actions | Windows、Ubuntu 和 Rust 1.100.1 最低版本检查通过。Linux portable 完成 EL8 构建、多发行版冒烟和 Xvfb 窗口测试。 |
| EL8 Release | glibc 2.28 和动态库检查通过。348 项回归通过、3 项跳过。Rocky Linux 8 断网冒烟 30 项通过。 |
| Rocky Linux 8 首次使用 | 断网、非 root、只读根文件系统。按新指引启动、查看 PNG 信息、解包并核对内容及拒绝覆盖、重定向 DOCX 正文，4 项通过。 |
| Windows 10 19045 宿主，发布版补测（2026-12-09） | 帮助、PNG 信息、ZIP 解包及拒绝覆盖、目录自动打包及 7z 回环、DOCX 重定向正文、CSV 与 JSON 导出，6 项通过。 |
| WSL 伪终端 | 图片实际绘制后可按 `q` 退出并恢复终端。音频使用 ALSA 空设备，按 `q` 退出并恢复终端。 |
| Windows Terminal + WSL2，发布版 DOCX F5（2026-12-09） | 取消本次运行的图形显示变量后，终端录屏文本确认 Esc 关闭 PDF 并回到原 DOCX，随后阅读器返回 0，终端设置恢复。另一次手测记录了 `q` 成功，但录屏文本只显示 Word 阅读器退出，完整 `q` 路径由伪终端对照实验验证。用户也观察到可用图形显示时，F5 预览窗口出现在 Windows 桌面。 |
| 发布附件 | Windows、Linux、对应源码、锁定依赖源码、许可与校验清单共 7 项通过 SHA-256 核对。 |

[主线 CI](https://github.com/vusiif/Toss/actions/runs/47508251121) · [Linux portable](https://github.com/vusiif/Toss/actions/runs/47508251124) · [v0.1.2 发布页](https://github.com/vusiif/Toss/releases/tag/v0.1.2)

早期伪终端脚本未回复终端探测和光标位置查询，未能稳定复现正常键盘交互。对照实验补齐回复后，单按 `q` 和 Esc 均能返回 Word，阅读器退出码均为 0。故意省略 PDF 阶段的终端状态回复时，仍可复现 `q` 未能返回。

### 首次使用补测

使用公开下载的二进制并核对 SHA-256。记下操作系统版本、是否走了 README、完成时间，以及失败时看到的提示和之后的动作。

上述 Windows 宿主补测通过命令行调用发布版。干净 Windows 的 Explorer 拖放仍需实测。

- [ ] 干净的 Windows 环境。断网，按 README 启动，分别拖入图片、ZIP 和目录。确认图片可关闭、输出位置可找到、再次处理时既有输出仍完整。
- [ ] 使用实际音频设备的 Linux 桌面。按 README 启动，查看图片或 PDF、播放带声音的视频，验证暂停、跳转和退出。
- [ ] 第一次接触 Toss 的使用者独立完成文件信息查询、解包和打开文档。记录卡住的位置以及当时能看到的帮助。

### v0.1.2 性能基线（2026-12-05）

使用公开发布的二进制，逐次启动新进程。从启动到重定向输出收完计时，每项 3 次预热、21 次计时。DOCX 为 8,000 段合成文档，核对首尾段落。进程内存单独取 3 次峰值的中位数。

| 环境 | `--help` 中位数 / P95 | PNG `info` 中位数 / P95 | DOCX 正文中位数 / P95 | DOCX 峰值驻留内存 |
|---|---:|---:|---:|---:|
| Windows 10 19045 原生 | 44.51 / 62.98 ms | 46.35 / 61.52 ms | 134.82 / 182.66 ms | 44.5 MiB |
| Ubuntu 26.04 WSL2，`/mnt/c` | 27.12 / 30.74 ms | 35.41 / 38.68 ms | 116.79 / 159.18 ms | 42.9 MiB |

宿主为 Ryzen 7 7840H。两组数据用于在各自环境复测后续版本。磁盘冷缓存、界面首帧和 4K 播放需使用各自的测量方法。

## v0.1 历史待测清单

更新日期：2026-10-15。这里记录已观察到的行为、尚未执行的验收及已接受的限制。
未测试不等于已失败，也不代表已经通过。清单用于按风险增量补测，不要求任何一位维护者覆盖所有设备、格式和场景。

### 验证基线

本次结果对应本地候选代码提交 `5e78cac`，不是对所有 GitHub 分支或未来版本的保证。
该候选代码尚有未推送提交；此文档分支只同步测试记录，不携带候选程序或其实现提交。

- 候选 Windows x64 程序：3,908,096 字节。
- SHA-256：`a0832711f042be0aca2b2eabf97fd9e76643dd6f31a7bc86b79c3470968f98e2`。
- 首轮来宾：Windows 10 22H2 x64，build 19045.6456；Windows PowerShell 5.1。
- 来宾已安装 VMware Tools 12.5.3，以及 VC++ 2015–2022 Redistributable x86/x64 14.40.33816。因此不能据此认定“没有额外 VC++ runtime 也能启动”已验证。

### 已有结果

| 项目 | 实际结果及边界 |
|---|---|
| 候选包完整性 | 部署时清单 41/41 文件哈希匹配；后续文档修改不计入这次部署结果 |
| 非 GUI 自动检查 | 10/10 通过：帮助、不存在文件、损坏 ZIP、路径穿越拒绝、未知内容信息回退、ZIP/7z/RAR5 解压、目录压缩及解压后逐文件 SHA-256 往返 |
| 退出码 | 帮助/有效操作/未知内容回退为 0；不存在文件为 4；损坏 ZIP 为 6；路径穿越拒绝为 1 |
| 图片窗口 | `panel.png` 实际显示测试图；尚未覆盖全部缩放、拖动和切换行为 |
| HEVC 软件播放 | 长 GOP 合成视频显示非黑画面；程序诊断明确为内置 HEVC、软件解码、静音视频 |
| HEVC 部分控制 | 受控窗口消息与截图确认暂停帧保持、窗口放大与恢复、右跳约 5 秒、Esc 退出；不能代替所有实际键盘、焦点和鼠标测试 |

### 待测：优先补齐的核心行为

2026-10-15 补充：在用户手动启动、保留当前状态的 Tiny10 上，已验证所有非回环网卡 Disabled、候选 EXE 哈希匹配，并实际运行 `--help` 返回 0。首次归档检查因验收脚本参数名不一致而中断，失败回执保留；同一 MiMo 会话修复任务内脚本后，以新 nonce 补测成功：目录打包和 7z 解压均返回 0，含中文和 emoji 名称的两个文件往返后集合与逐文件 SHA-256 一致，回执 success=true。该来宾为精简的 Windows 10 Enterprise LTSC 2021 / 21H2，build 19044.1889，已装 VMware Tools 13.1.5 及 VC++ x86/x64 14.40.33816。用户已接受当前 Tiny10 作为首版运行环境验收基准，不再要求无额外运行库或标准 Win10 22H2 的独立验证；这不表示这两种环境已经实测。仅确认帮助和归档路径的离线行为，声音、查看操作和完整 GUI 交互仍未验证。

可以逐项由不同测试者补充；有失败时保留输入和日志，先定位，再决定修复。

首版基准决策（2026-10-15）：用户决定先发布 v0.1.0，媒体与 GUI 的剩余验收改为发布后收集反馈和增量补测，不作为首版发布门槛。本轮没有新增媒体/GUI 运行证据；相关项目保留待测状态，不因推迟而记为失败或通过，也不自动恢复测试。

- [x] **首版运行环境启动（当前 Tiny10）**：用户接受当前 Tiny10 为环境验收基准；候选哈希匹配，离线 `--help`、目录打包及 7z 解压往返通过。无额外 VC++ runtime、标准 Win10 22H2 不再是首版发布门槛，不要求卸载运行库或重装系统。
- [ ] **断网启动**：离线情况下重复帮助、归档和查看操作；不依赖下载、联网激活编解码器或开发机额外 DLL。
- [ ] **原生音频**：`tests/corpus/media/tone.wav` 能自然结束，实际可听到声音；分别记录程序结果和来宾音频设备/声音重定向条件，不能只凭退出码判断有声。
- [ ] **原生视频**：`tests/corpus/media/tone.mp4` 画面可见、声音正常、自然结束；暂停/恢复和关闭有效。
- [ ] **Unicode 路径**：`tests/corpus/image/unicode 中文 😊.png`、`tests/corpus/media/hevc 中文.mkv`；路径含中文、emoji、空格时能打开，画面和关闭正常。
- [ ] **图片完整交互**：缩放、拖动、左右切换、Esc/标题栏关闭；窗口焦点切换后仍有效。
- [ ] **HEVC 完整交互**：用实际键盘测试 Space 暂停/恢复、左右 ±5 秒、F 放大/恢复、Esc 和标题栏关闭；覆盖跳转中退出、恢复播放至自然结束、接近起点/终点的跳转。
- [ ] **4K / 高位深 HEVC**：使用自有或可再分发的合成样本，检查非黑画面、可退出、失败诊断。软件解码线程数由 FFmpeg 自动选择，实时 4K 吞吐须另行测量。
- [ ] **拖放入口及重复运行**：归档和目录拖到 exe 后选择正确操作；解压不静默覆盖既有同名目录；重复执行的输出可区分且内容完整。

### 待测：后续扩展兼容性

这些属于扩大覆盖面，不应因为暂未逐项执行而伪称失败或无限阻塞开发。

- [ ] 无额外 VC++ runtime、标准 Win10 22H2 的独立兼容性验证：可按需后续补测，非首版发布门槛；当前没有此项通过证据。

- [ ] 更多图片尺寸、宽高比和损坏图片；格式按已实现后端范围选择。
- [ ] 更多原生媒体格式与编码组合，含只有音频、只有视频及不受支持的编码；核对诊断和退出行为。
- [ ] 长文件、长 GOP、不同帧率、可变帧率、截断或损坏媒体；区分可接受截断 EOF 与可报告的解码错误。
- [ ] 不同 CPU/GPU/驱动、显示缩放、多显示器、窗口调整及不同 Win10/Win11 环境；每次记录实际系统版本。
- [ ] 更深归档层级、更多成员、Unicode 文件名、Windows 保留名、非法路径及更广的损坏输入；确认拒绝不会写到目标目录之外。
- [ ] 继续有界模糊测试，必要时增加覆盖率引导 fuzz；已有无引导变异次数不等于覆盖了全部输入。

### 已接受的首版范围

- 用户于 2026-10-15 接受当前 Tiny10 作为首版运行环境验收基准；无额外运行库与标准 Win10 22H2 的独立验证移出首版门槛。保留实际系统、Tools、运行库信息和验证边界，其他功能待测项不因此自动通过。

- 归档展开没有容量/成员数硬上限，实测约 65 KB 可展开为 64 MB。资源上限留到 v0.2；这不是待测清单中要求首版立即实现的功能。
- 首版 HEVC 软件路径为静音、CPU、单线程；首版不承诺软件音频或实时 4K。
- Linux 图片/媒体、ARM64 和 macOS 未在本轮新增或验证，不能仅凭该清单认定已有支持。
- 静态 CRT 的 GPL System Library 及 Microsoft 分发问题已于 2026-10-15 形成记录在 `RELEASING.md` 的工程解释；维护者确认当前使用符合免费条件的 Community 许可。工具链或许可依据变更时重新审查；这不是法律保证，运行测试也不能替代许可依据。
- README 在第一版 release 发布后更新。

### 如何补充结果

在 issue、PR 或此文件中提供以下信息即可。不要上传账户密码、私人路径或无权再分发的媒体。

```text
测试日期：
提交 / 发布版本 / 程序 SHA-256：
系统版本与架构：
虚拟机 / 实机、Tools、运行库和音频设备状态：
清单项目：
输入样本及来源（可公开的最小复现）：
操作步骤：
预期结果：
实际结果与退出码：
结论：通过 / 失败 / 环境不满足 / 未测试
日志或截图（如适用）：
```

只在有实际证据时勾选对应项。不同版本和不同环境的结果分别记录，部分通过不要写成整组通过。
