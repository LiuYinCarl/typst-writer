# [bug] 插入：assets 下同名图片被静默覆盖

issue: #64（https://github.com/LiuYinCarl/typst-writer/issues/64）

## 复现结论

已复现（静态核实：代码审读；未实机操作）。

## 证据清单

- 覆盖实现：`crates/tw-markup/src/insert.rs:203-208`

  ```rust
  pub fn copy_image_to_assets(document: &Path, image: &Path) -> std::io::Result<PathBuf> {
      let destination = asset_destination(document, image);
      std::fs::create_dir_all(assets_dir(document))?;
      std::fs::copy(image, &destination)?;
      Ok(destination)
  }
  ```

  模块文档（`insert.rs:194-202`）写明「Name collisions overwrite the existing copy ... no `-1`/`-2` dedup」，是有意策略，但没有区分「同一张图的更新版」与「另一张同名的图」。
- 现有测试钉住了覆盖行为：`insert.rs` 的 `copy_places_the_image_into_the_assets_directory`（Collision policy: the same name overwrites）。
- 无确认：`crates/tw-app/src/workspace.rs:1658-1672` 的 `finish_image_insert` 直接 `asset_reference(&destination)` → `apply_format(insert_literal(...))`；复制在后台任务里完成（`workspace.rs:1619-1623`），期间没有检查目标是否已存在。
- 同类路径：`crates/tw-app/src/workspace/export.rs:91-96` 的 PNG 导出对每页 `std::fs::write(&path, bytes)`，所选目录里的同名文件被覆盖。

## 疑似模块

导出 / 文件（插入图片）
