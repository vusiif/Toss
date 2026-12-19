# Toss 验收记录

## 2026-12-19 独立终端文本阅读器

[开发示例](examples/text_reader.rs) 和 [按键说明](README.md#standalone-terminal-reader-development-example)。以 `1a9e3ad0` 为基线，Windows、Rust 1.100.1。使用 `cargo build --locked --offline --release --example text_reader --target-dir target/text-reader` 构建。每个样本单独启动隐藏控制台，先预热一次，再跑五轮取中位数。计时从启动进程到实际读到含标记的首屏，工作集取自阅读器进程。峰值截至最后一次交互，包含后台任务和终端绘制。与下节仅测文件读取的数字分开看。

| 合成样本 | 首屏 ms | 首屏工作集 MiB | 峰值工作集 MiB |
| --- | ---: | ---: | ---: |
| 512 MiB，4194304 行 | 22.6 | 6.18 | 6.54 |
| 约 128 MiB 的长行，随后 1 行 | 23.2 | 6.14 | 6.36 |
| 追加后再截断 | 28.0 | 6.11 | 6.19 |
| GB18030、UTF-16 LE / BE 小文件 | 22.1–28.2 | 6.10–6.11 | 6.11 |

- 大日志每行 128 字节。首屏后暂停和恢复索引，取消未命中的搜索，首尾往返，跳转第 99999 行，循环访问第 500 和第 200000 行的两条命中。长行样本的 `needleX` 从零基字节偏移 65532 开始，横跨 64 KiB 边界，验证按列跳转、左右滚动和搜索自动定位。
- 追加和截断后均验证变化提示和手动重载。无效 UTF-16 数据导致解码失败，Windows 和 WSL 均检查退出后终端模式和备用屏幕恢复。另检查非终端输入拒绝、WSL 伪终端搜索、控制序列不生效。
- `cargo test --locked --offline --test text_reader --example text_reader` 在 Windows 最小构建、全特性以及 WSL 最小构建各通过 7 项读取测试和 5 项[交互状态测试](examples/text_reader/tests.rs)，各忽略 1 项手动测量。Windows 最小构建完整测试 169 通过、4 忽略，全目标全特性严格 Clippy 和格式检查通过。

[工作线程](examples/text_reader.rs) 交替推进视口、索引和搜索，共用同一文件句柄，每项每轮最多读取 64 KiB。输入队列和待绘帧均有上限。搜索保留前 4096 个命中行及首个命中的显示列。视口最多显示 256 行、1024 列，按字符估算终端宽度，复杂组合字符和表情的宽度可能与终端不同。文件变化依赖长度及修改时间，未提供不可变快照。当前示例不改变正式文件分派。

## 2026-12-19 大文件文本阅读原型

[读取原型](examples/text_reader/scan.rs) 和 [测量入口](tests/text_reader.rs) 在此阶段仅编进测试。基线 `20b510b8`，复用锁文件里的 encoding_rs 0.8.35。没有新增文件识别、命令或终端界面。下文的首屏是从打开文件到取得至多 24 行或 16 KiB UTF-8 文本的时间，尚未计入终端排版和绘制。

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
