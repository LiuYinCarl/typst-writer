### 现象

「插入图片」把选中的图片复制到文档旁的 `assets/`，文件名保持原名；`assets/` 下已有同名文件时直接覆盖——`copy_image_to_assets` 调用 `std::fs::copy`（`crates/tw-markup/src/insert.rs:203-208`），界面上没有任何确认或提示（`crates/tw-app/src/workspace.rs:1658-1672` 的 `finish_image_insert`）。从另一个目录选一张同名的不同图片，会把文档（或同目录其他文档）正在引用的旧图悄悄换掉，属于用户数据丢失风险。预期：目标已存在且内容不同时先询问，默认不覆盖。

### 复现步骤

1. 文档所在目录已有 `assets/figure.png`，且被文档引用。
2. 从别的目录选另一张也叫 `figure.png` 的图片，执行「插入图片」。
3. 旧图被覆盖，没有出现任何提示。

### 复现结论

已复现（复现方式：代码审读；tw-markup 现有单测 `copy_places_the_image_into_the_assets_directory` 明确断言了覆盖行为；未实机操作）。

### 期望 vs 实际

- 期望：目标存在且内容不同时询问「覆盖 / 重命名 / 取消」，默认不覆盖。
- 实际：静默覆盖。模块文档把它写成有意策略（「re-inserting an updated image refreshes the copy」），但没有区分「重新插入同一张图的更新版」与「另一张同名的图」。

### 环境

- 版本 / build：main @ 0a7366c
- 系统 / 设备：与平台无关
- 入口：本地 Debug / Release 均如此

### 证据

- 见 docs/bugs/2026-12-26-asset-overwrite-no-confirm/

### 疑似模块

导出 / 文件（插入图片）

### 其他

- 「导出 PNG」同样用 `std::fs::write` 直接写入用户选择的目录（`crates/tw-app/src/workspace/export.rs:91-96`），同名文件被覆盖；风险低于图片资产，可一并处理。
- 来源：2026-12-26 全量代码 review。
