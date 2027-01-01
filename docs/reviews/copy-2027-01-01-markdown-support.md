# 文案评审：Markdown 支持（编辑、大纲与原生预览）

- 日期：2027-01-01
- 分支：feat/markdown-support（6b80457 / a94c220 / d10e57b）
- 结论：pass

## 改动面

本次新增用户可见字符串：状态栏指示 1 条、预览页脚 1 条、拒绝提示 4 条（格式化、导出 PDF、导出 PNG、agent export-pdf）、无头编译拒绝 1 条、agent status 新字段 kind/compile 的取值（typst/markdown/n/a/markdown）。仓库单语言中文、无翻译表，逐条人工核对。

## 逐条核对

| 类别 | 文案 | 结论 |
|---|---|---|
| 状态栏 | 「Markdown」 | 与 typst 侧「正在编译/已编译/编译失败」并列时语义清楚：这是格式名而非状态名，刻意区别于编译结果；中性点配色与之呼应 |
| 页脚 | 「Markdown 预览」 | 与页管线页脚「N 页 / 正在编译…」同位同字号；说清渲染方式 |
| 提示 | 「Markdown 文档暂不支持 Typst 格式化命令」 | 三段式缺一可容忍（是什么挡住 + 格式名），「暂不」留出后续映射的余地；与既有「请先保存文档后再插入图像」的通知风格一致 |
| 提示 | 「Markdown 文档暂不支持导出 PDF」「…导出 PNG」 | 对象（导出）+ 原因（格式）完整；Info 级别不吓人 |
| agent | 「{路径} 是 Markdown 文档；agent compile 只编译 Typst 源」 | 说清事实 + 边界，与「未知模板 `x`；agent templates 查看全部」同构 |
| agent | 「Markdown 文档暂不支持导出 PDF」（export-pdf 回复） | 与 GUI 文案逐字一致——人与 agent 看到同一句话 |
| status 取值 | kind: typst/markdown；compile.state: n/a；format: markdown | JSON 值全小写英文，与既有 "compiling"/"ok"/"failed" 同风格；n/a 直白表达「不适用」 |
| 术语 | Markdown / Typst / 大纲 / 预览 | 与全仓既有用法一致；「文档」「源」区分保持（agent 文档句用「Typst 源」） |
| 标点 | 全角中文标点、无 emoji、无空话（「敬请期待」类） | 通过 |
| 禁用项 | 无 emoji、无装饰符号 | 通过 |

## 备忘（P3）

「暂不支持」四条提示的措辞刻意未承诺时间；若后续轮次实现 md 格式化映射，只需删掉对应提示分支，文案无残留。
