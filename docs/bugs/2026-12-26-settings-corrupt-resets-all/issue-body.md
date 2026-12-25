### 现象

`settings::load`（`crates/tw-app/src/settings.rs:278-285`）用 `serde_json::from_str::<Settings>(&text).map(Settings::sanitized).unwrap_or_default()` 解析设置：文件里任一字段类型不符（例如手改后 `"zoom": "1.5"`，或 `recent_files` 里出现非字符串项），整份设置就回退为默认值。下一次 `save_settings()`——切换任意视图开关、打开文件、缩放手势都会触发——随即把默认值写回磁盘，用户原有设置全部丢失。同一个加载器对 `document_view_overrides` 却做了逐条容错（`deserialize_view_overrides`，`settings.rs:250-261`），两处口径不一致。

预期：单个字段损坏只丢该字段，其余保留；覆盖损坏文件前留备份。

### 复现步骤

1. 退出应用，编辑数据目录下的 `settings.json`，把 `zoom` 改成字符串 `"1.5"`。
2. 启动应用：外观、面板显隐、最近文件等全部回到默认。
3. 切换任意视图开关后退出，检查 `settings.json` 已被默认值覆盖。

### 复现结论

已复现（复现方式：代码审读，分支唯一；未实机操作）。

### 期望 vs 实际

- 期望：逐字段容错（损坏字段取默认值）；加载到无法识别的文件时先备份原文件再允许覆盖。
- 实际：全量回退并被覆盖。

### 环境

- 版本 / build：main @ 0a7366c
- 系统 / 设备：与平台无关
- 入口：本地 Debug / Release 均如此

### 证据

- 见 docs/bugs/2026-12-26-settings-corrupt-resets-all/

### 疑似模块

数据模型 / 存储（设置）

### 其他

- 来源：2026-12-26 全量代码 review。
