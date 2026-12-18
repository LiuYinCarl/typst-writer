## 安装

### macOS（Apple Silicon）

```sh
tar -xzf typst-writer-*-aarch64-apple-darwin.tar.gz
# 把 Typst-writer.app 拖入 /Applications

# 构建未经公证，首次打开前先移除隔离标记
xattr -dr com.apple.quarantine /Applications/Typst-writer.app
```

### Linux（x86_64，X11 或 Wayland）

```sh
tar -xzf typst-writer-*-linux-x86_64.tar.gz
cd typst-writer-*-linux-x86_64
./typst-writer 文档.typ
```

运行时依赖系统的 `libwayland`、`libxkbcommon`、`libfreetype`、
`libfontconfig`（主流发行版的桌面环境通常已自带；缺失时用包管理器安装，
Debian/Ubuntu：`sudo apt install libwayland-client0 libxkbcommon0
libfreetype6 libfontconfig1`）。

### Windows（x86_64）

解压 `typst-writer-*-windows-x86_64.zip`，运行其中的 `typst-writer.exe`
（可带文档路径参数）。

---

可选：把 `tinymist` 放入 PATH 以启用补全 / hover / 跳转定义
（macOS：`brew install tinymist`）。未安装时仍可编辑、实时预览与导出
PDF，诊断来自进程内编译器。

发布前已在工作流中执行门禁（fmt / clippy / test）；本版本对应的 commit
列表见发布页上方的 Commits 区域。
