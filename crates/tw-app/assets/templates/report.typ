// 中文报告：封面（题目、作者、日期）、摘要、多级标题骨架与参考文献占位，适合课程报告与技术文档。
#set page(paper: "a4", margin: 2.5cm, numbering: "1")
#set text(size: 11pt, lang: "zh")
#set heading(numbering: (..nums) => nums.pos().map(str).join(".") + h(0.5em))
#set par(justify: true, leading: 1.1em)

// ---- 封面 ----
#align(center)[
  #v(5cm)
  #text(size: 24pt, weight: "bold")[报告题目]
  #v(1cm)
  #text(size: 12pt)[作者：姓名或小组名单]
  #v(0.2cm)
  #text(size: 12pt)[日期：#datetime.today().display("[year] 年 [month] 月 [day] 日")]
]
#pagebreak()

// ---- 摘要（不编号）----
#heading(numbering: none)[摘  要]
#h(2em)本报告围绕……展开，先说明背景与目标，再给出方法与实现，最后通过实验验证效果并总结不足。请把这一段替换为 200 至 400 字的中文摘要。

#v(0.5cm)
*关键词：*关键词一；关键词二；关键词三

// ---- 正文骨架 ----
= 引言
== 研究背景
简要说明选题来源、应用场景与已有工作的不足。

== 本文工作
概括报告的主要贡献与组织结构。

= 方法与实现
== 总体设计
描述整体流程、模块划分与关键决策，可配合 #emph[图 1] 说明。

== 关键技术
展开 2 至 3 个实现要点，例如数据结构选择、算法流程或性能优化。

= 实验与分析
== 实验设置
说明数据、对比对象与评价指标。

== 结果分析
给出数据与图表，解释现象与原因。

= 结论
总结全文，指出局限与后续工作。

// ---- 参考文献占位 ----
// 正式写作时取消下一行注释并提供参考文献文件（内置 bibliography 支持 BibTeX 与
// Hayagriva YAML，无需外部包）：
// #bibliography("refs.bib", title: "参考文献", style: "gb-7714-2015-numeric")
