## 安装（macOS，Apple Silicon）

```sh
# 解压后把 Typst-writer.app 拖入 /Applications
tar -xzf typst-writer-*-aarch64-apple-darwin.tar.gz

# 构建未经公证，首次打开前先移除隔离标记
xattr -dr com.apple.quarantine Typst-writer.app
```

可选：把 `tinymist` 放入 PATH 以启用补全 / hover / 跳转定义
（`brew install tinymist`）。未安装时仍可编辑、实时预览与导出 PDF，
诊断来自进程内编译器。

发布前已在工作流中执行完整门禁（fmt / clippy / test）；本版本对应的
commit 列表见发布页上方的 Commits 区域。
