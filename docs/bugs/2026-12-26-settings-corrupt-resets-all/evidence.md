# [bug] 设置：settings.json 任一字段类型错误即整体回退默认

issue: #63（https://github.com/LiuYinCarl/typst-writer/issues/63）

## 复现结论

已复现（静态核实：代码审读；未实机操作）。

## 证据清单

- 全有或全无的解析：`crates/tw-app/src/settings.rs:278-285`

  ```rust
  pub fn load(path: &Path) -> Settings {
      match std::fs::read_to_string(path) {
          Ok(text) => serde_json::from_str::<Settings>(&text)
              .map(Settings::sanitized)
              .unwrap_or_default(),
          Err(_) => Settings::default(),
      }
  }
  ```

  `Settings` 没有 `deny_unknown_fields`，未知键会被忽略；但任何**已知字段的类型错误**都会让整次 `from_str` 失败并落到 `unwrap_or_default()`。
- 对照：同文件的 `deserialize_view_overrides`（`settings.rs:250-261`）对覆盖列表逐条 `filter_map(|entry| serde_json::from_value(entry).ok())`，注释写明目的是「one corrupted entry ... is skipped instead of losing every setting」——这个保护只覆盖了那一个列表。
- 覆盖路径：`WorkspaceView::save_settings`（`crates/tw-app/src/workspace.rs:1455-1460`）无条件 `settings::save(&path, &self.settings)`；触发点包括 `toggle_side`（`workspace.rs:2296-2303`）、`record_recent_file`（`workspace.rs:1479-1483`）等。`settings::save`（`settings.rs:288-297`）直接重写目标文件，不保留原文件。

## 疑似模块

数据模型 / 存储（设置）
