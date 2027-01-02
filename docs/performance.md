# 性能测试套件

项目通过 `crates/tw-app/examples/perf-suite.rs` 提供一套可复跑、可门禁、可留基线
的性能测试。全部场景在 release 构建下运行，用中位数（median）对比绝对预算与可选
基线，避免 debug 构建的 typst 布局开销污染数字。绝对预算按仓库参考基线的中位数
留约 4–10 倍余量（亚毫秒操作设 1 ms 下限），用来拦截数量级/数倍退化；机器相关的
精细跟踪交给 `--baseline`。

## 运行

```sh
make bench                         # 默认场景（10 KB / 100 KB）
make bench ARGS="--json perf.json" # 同时输出 JSON 报告
make bench ARGS="--baseline perf/baseline.windows-x86_64.json"
make perf-full                     # 加上 1 MB 大文档压力场景
# 或者直接：
cargo run --release -p tw-app --example perf-suite -- [OPTIONS]
```

Windows / macOS / Linux 均可运行；首次 release 构建需要几分钟，运行本身约
5–20 秒（`--full` 因 1 MB 编译会明显更久）。debug 构建默认被拒绝，确有需要时
可加 `--allow-debug`。

常用选项：

| 选项 | 作用 |
|---|---|
| `--full` | 追加 1 MB 文档的编辑路径与引擎冷/热编译场景 |
| `--only <子串>` | 只跑 group 或 scenario 名包含该子串的场景；不匹配的场景在构造文档/引擎和预热之前就跳过，便于单点排查 |
| `--json <路径>` | 原子写出完整 JSON 报告（元数据、指标、预算/基线判定） |
| `--write-baseline <路径>` | 将本次 median 记录为基线文件；与 `--only` 互斥，且只在全部场景通过预算、无基线失败时原子写入（见下文） |
| `--baseline <路径>` | 对比基线；median 超过 `基线 × tolerance` 视为回归 |
| `--allow-cross-platform` | 允许对比 os/arch/profile/package_version 不同的基线（suite/schema 仍必须一致） |
| `--tolerance <倍数>` | 基线对比容差，默认 `2.0` |
| `--allow-debug` | 允许用 debug 构建测量（数字不可作为性能结论） |

任意场景超过绝对预算、或 `--baseline` 对比出现回归时，进程以状态码 1 退出；
`--baseline` 没有任何可比场景（`compared == 0`）也按基线失败以状态码 1 退出；
`--only` 没有匹配场景、基线元数据不匹配、参数错误时以状态码 2 退出。

## 场景与预算

所有文档都是合成的 Typst 混排文本（标题、中文/英文正文、数学公式、列表），大小
约 10 KB / 100 KB / 1 MB。每个场景先预热（不计入样本），再计时若干次，报告中
给出 median / p95 / min / max。**门禁只约束 median**；p95 是观察值——引擎类场景
只有 1–5 个样本（1 MB 甚至只有 1 个），此时 p95 实际上等于最大值，不具备统计显著性，
不要拿它做严格回归判定。绝对预算是相对参考基线中位数的合理倍数，见下一节；机器
相关的精细回归请用 baseline 对比。

当前绝对预算（median，毫秒；按当前 release 实测中位数留约 4–10 倍余量）：

| 场景 | 10 KB | 100 KB | 1 MB |
|---|---:|---:|---:|
| `edit.rope_to_string` | 1 | 1 | 5 |
| `edit.stats` | 2 | 10 | 100 |
| `edit.dirty_hash` | 1 | 1 | 2 |
| `edit.outline` | 2 | 20 | 400 |
| `edit.position_utf16` | 1 | 1 | 4 |
| `edit.did_change_json` | 1 | 2 | 15 |
| `engine.cold_landing` | 500 | 5 000 | 50 000 |
| `engine.warm_landing` | 200 | 2 000 | 50 000 |

其余固定场景的预算：`markup.wrap_bold.100kb` / `markup.wrap_font.100kb` 15 ms、
`markup.wrap_color.100kb` / `markup.heading_line.100kb` 1 ms、
`engine.font_families` 1 ms、`engine.pdf_export.small` 150 ms、
`preview.rgba_to_bgra.a4` 25 ms、`preview.page_to_render_image.a4` 20 ms、
`font_picker.filter_fonts.*` 1 ms。这些数字写在 `perf-suite.rs` 的预算函数/常量里；
参考基线 JSON 里保留的 `budget_ms` 只是生成基线时的历史值，门禁以当前代码为准。
预算锚定的是本仓库当前实现（例如大纲解析、选区包裹在近期改动后的实测成本），
其他 crate 的性能变化后应重新测量并按同样原则调整，而不是长期沿用历史数字。

### 编辑路径 `edit.*`

模拟一次击键在主线程上运行的应用侧纯组件（不含 GPUI 编辑器内部）：

- `edit.rope_to_string.*`：Rope 整体物化为 String
- `edit.stats.*`：`DocStats::of_str` 全文统计
- `edit.dirty_hash.*`：全文哈希判脏
- `edit.outline.*`：`tw_markup::outline::outline` 全文大纲
- `edit.position_utf16.*`：中点字节偏移 → UTF-16 位置
- `edit.did_change_json.*`：LSP 全文 `didChange` JSON 构造与序列化

### 标记变换 `markup.*`

在 100 KB 文档中部选区上运行纯文本编辑计划：

- `markup.wrap_bold.100kb` / `markup.wrap_font.100kb` / `markup.wrap_color.100kb`
- `markup.heading_line.100kb`（整行标题转换）

### 引擎 `engine.*`

- `engine.cold_landing.<size>`：每次样本使用计时前新建、从未编译过该文档的 `Engine`
  （`Engine::new` 的字体加载与初始化**不计入**样本），计时 submit → compile → 渲染
  全页位图；也就是「新引擎首次编译落地」的成本
- `engine.warm_landing.<size>`：同一引擎预热后，每次修改一个字母再编译渲染
  （真实击键后编译落地形态；`meta.typst_compile_ms` 为 typst 布局本身耗时）
- `engine.font_families`：枚举全部可用字体家族（内含系统字体，数量随机器变化）
- `engine.pdf_export.small`：小文档重新编译并导出 PDF

### 预览与字体 `preview.*` / `font_picker.*`

- `preview.rgba_to_bgra.a4`：A4 @ 2 px/pt（1190×1684）RGBA → BGRA 通道交换
- `preview.page_to_render_image.a4`：引擎页位图 → GPUI `RenderImage`
- `font_picker.filter_fonts.empty/query/miss`：用引擎实际字体列表跑字体筛选（空查询、
  `sans mono` 查询、无匹配查询）

### 不覆盖的部分

套件是 headless 的，**不测** GPUI 帧时间、GPU 提交、窗口合成、系统 IME 注入延迟
和真实鼠标事件分发；这些需要带显示的 UI 测试或运行中的性能剖析。现有
`crates/tw-app/tests/ui_render` 只验证功能正确性，不做帧率断言。

## 基线管理与回归判定

基线文件是机器相关的（OS / CPU / 编译器等都会影响数字），建议按平台记录，例如：

```sh
make bench ARGS="--write-baseline perf/baseline.windows-x86_64.json"
make bench ARGS="--baseline perf/baseline.windows-x86_64.json --tolerance 1.5"
```

仓库附带一份 Windows x86_64 参考基线 `perf/baseline.windows-x86_64.json`（包含
`--full` 的全部 35 个场景），用于同平台回归对比；其他平台请先生成自己的基线。
默认容差 2.0x，低于基线的样本不判失败。

基线元数据会与当前运行核对：`suite` 与 `schema` 必须一致（格式不兼容直接拒绝，
`--allow-cross-platform` 也不放行）；`os`、`arch`、`profile`、`package_version`
任一不一致时拒绝，只有显式加 `--allow-cross-platform` 才继续对比。基线里没有任何
与本次运行同名的场景（`compared == 0`）视为失败，而不是静默通过。

`--write-baseline` 只在「完整且通过」的运行后原子写入（先写同目录临时文件再 rename）：
与 `--only` 组合会在参数解析阶段被拒绝；任何预算失败或基线回归都会让进程以状态码 1
退出且不写基线；空结果或无样本也不会写。

基线格式为 JSON：

```json
{
  "metadata": { "suite": "typst-writer-perf", "schema": 1, "os": "windows", "arch": "x86_64", "profile": "release", "created_at_unix": 0 },
  "results": {
    "edit.stats.10kb": { "median_ms": 0.1, "p95_ms": 0.2, "min_ms": 0.1, "max_ms": 0.2, "samples": 30, "budget_ms": 5.0, "passed_budget": true, "meta": null }
  }
}
```

`--baseline` 只比较两边都有的场景：当前场景不在基线里记为 `not-in-baseline`，不判失败；
超过容差记为 `REGRESSION`。`--json` 报告包含完整结果与失败列表，适合挂到本地脚本或
性能看板。

## CI 与门禁说明

性能套件目前**不放进** PR/Release 的 `gate`：release 构建本身耗时数分钟，且共享
runner 的 CPU 抖动会让绝对预算/基线对比不稳定。需要时在本地或专用机器上跑
`make bench` / `make perf-full`；`make gate` 包含 fmt-check / clippy / test /
coverage / cargo-deny，不包含性能套件。预算和基线可在后续有稳定性能机器后接入
独立 workflow。

## 数字解读注意事项

- 首次运行包含 release 构建时间，不计入表格；表格只计预热后的场景样本。
- `engine.cold_landing` 包含「新引擎首次编译」成本，但**不含** `Engine::new` 的字体
  加载与初始化（那是计时前准备）；连续输入时引擎会合并待编译提交且
  comemo 缓存命中，`engine.warm_landing` 更接近日常击键体感。
- 字体列表来自本机 `EngineConfig::default()` 扫描到的系统字体 + 内置字体，
  `engine.font_families` / `font_picker.*` 的 `meta.fonts` 在不同机器上会不同。
- 需要对比优化前后时，保持同一台机器、同一编译配置，并用 `--write-baseline`
  记录优化前的数字。

## Windows 参考数字

2027-01-02 在当前分支的 Windows x86_64 开发机上分组实测的典型结果（release，单位 ms）：

| 场景 | median | 备注 |
|---|---:|---|
| `edit.stats.100kb` | ~1.2–2.0 | 全文分词统计，单次击键路径最大项 |
| `edit.outline.100kb` | ~3.2 | 全文大纲（当前实现） |
| `markup.wrap_bold.100kb` | ~2.5 | 选区包裹 |
| `markup.wrap_font.100kb` | ~2.1 | 选区包裹 |
| `engine.cold_landing.100kb` | ~840 | 68 页，完整编译+渲染 |
| `engine.warm_landing.100kb` | ~260 | 单字母编辑后编译+渲染 |
| `engine.cold_landing.1mb` | ~9200 | 696 页 |
| `engine.warm_landing.1mb` | ~8300 | 696 页，comemo 热缓存 |
| `preview.page_to_render_image.a4` | ~2.8 | A4 @ 2 px/pt |
| `font_picker.filter_fonts.query` | ~0.03 | 222 个字体家族 |

注意：仓库内的 `perf/baseline.windows-x86_64.json` 生成于更早的实现（当前分支对
大纲、选区包裹与引擎有后续改动），直接 `--baseline` 对比会把这些差异报成
`REGRESSION`；确认当前性能后应重新 `--write-baseline` 更新该文件。上表数字是
当前实现重新标定绝对预算的依据。
