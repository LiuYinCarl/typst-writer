// 幻灯片：横向页面与标题页、内容页约定，仅用内置能力，适合快速分享与课程讲义。
// flip 的正式参数名为 flipped：交换纸张宽高，得到横向页面。
#set page(flipped: true, paper: "a4", margin: 1.6cm, numbering: "1 / 1")
#set text(size: 15pt, lang: "zh")

// ---- 标题页约定：第一页只放题目、作者与日期 ----
#align(center)[
  #v(7cm)
  #text(size: 30pt, weight: "bold")[演示文稿标题]
  #v(0.5cm)
  #text(size: 16pt)[汇报人 · #datetime.today().display("[year] 年 [month] 月")]
]
#pagebreak()

// ---- 内容页约定：每个一级标题一页，要点用列表，写满后手动 #pagebreak() 分页 ----
= 背景与动机
- 要点一：用一句话说明背景
- 要点二：指出要解决的问题
- 要点三：说明为什么现在做

#pagebreak()

= 方案概览
== 思路
- 核心思路用两三句话讲清楚
- 配合图示更直观：
// #image("figures/architecture.png", width: 60%)

== 里程碑
+ 第一阶段：……
+ 第二阶段：……

#pagebreak()

= 总结
- 回顾三个关键结论
- 给出下一步计划与问题收集方式

// 如需更多页，复制“内容页”结构即可；页面为横向（flip: true），
// 投影与导出 PDF 时保持 16:9 之外的比例也能正常显示。
