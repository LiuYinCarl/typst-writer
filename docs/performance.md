# 性能测试套件

项目通过 `crates/tw-app/examples/perf-suite.rs` 提供一套可复跑、可门禁、可留基线
的性能测试。全部场景在 release 构建下运行，用中位数（median）对比绝对预算与可选
基线，避免 debug 构建的 typst 布局开销污染数字。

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
| `--only <子串>` | 只跑 group 或 scenario 名包含该子串的场景，便于单点排查 |
| `--json <路径>` | 写出完整 JSON 报告（元数据、指标、预算/基线判定） |
| `--write-baseline <路径>` | 将本次 median 记录为基线文件 |
| `--baseline <路径>` | 对比基线；median 超过 `基线 × tolerance` 视为回归 |
| `--tolerance <倍数>` | 基线对比容差，默认 `2.0` |
| `--allow-debug` | 允许用 debug 构建测量（数字不可作为性能结论） |

任意场景超过绝对预算、或 `--baseline` 对比出现回归时，进程以状态码 1 退出；
`--only` 没有匹配场景时以状态码 2 退出。

## 场景与预算

所有文档都是合成的 Typst 混排文本（标题、中文/英文正文、数学公式、列表），大小
约 10 KB / 100 KB / 1 MB。每个场景先预热（不计入样本），再计时若干次，报告中
给出 median / p95 / min / max。预算故意留了宽余量（通常为数倍到数十倍于本机实测），
用来拦截数量级退化而不是硬件/负载波动；机器相关的精细回归请用 baseline 对比。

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

- `engine.cold_landing.<size>`：每次全新 `Engine`，完整 submit → compile → 渲染全页位图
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
`make bench` / `make perf-full`；`make gate` 仍只包含 fmt / clippy / test / coverage。
预算和基线可在后续有稳定性能机器后接入独立 workflow。

## 数字解读注意事项

- 首次运行包含 release 构建时间，不计入表格；表格只计预热后的场景样本。
- `engine.cold_landing` 包含典型首次编译成本；连续输入时引擎会合并待编译提交且
  comemo 缓存命中，`engine.warm_landing` 更接近日常击键体感。
- 字体列表来自本机 `EngineConfig::default()` 扫描到的系统字体 + 内置字体，
  `engine.font_families` / `font_picker.*` 的 `meta.fonts` 在不同机器上会不同。
- 需要对比优化前后时，保持同一台机器、同一编译配置，并用 `--write-baseline`
  记录优化前的数字。

## Windows 参考数字

2027-01-01 在一台 Windows x86_64 开发机上 `--full` 的典型结果（release，单位 ms）：

| 场景 | median | 备注 |
|---|---:|---|
| `edit.stats.100kb` | ~1.2–2.0 | 全文分词统计，单次击键路径最大项 |
| `edit.outline.100kb` | ~0.1–0.2 | 全文大纲 |
| `engine.cold_landing.100kb` | ~160 | 68 页，完整编译+渲染 |
| `engine.warm_landing.100kb` | ~154 | 单字母编辑后编译+渲染 |
| `engine.cold_landing.1mb` | ~7900 | 696 页 |
| `engine.warm_landing.1mb` | ~3100 | 696 页，comemo 热缓存 |
| `preview.page_to_render_image.a4` | ~3 | A4 @ 2 px/pt |
| `font_picker.filter_fonts.query` | ~0.03 | 222 个字体家族 |
