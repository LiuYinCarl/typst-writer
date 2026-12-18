// 个人简历：单页紧凑排版，联系方式、教育背景、工作经历与技能分节，适合求职投递。
#set page(paper: "a4", margin: 1.6cm)
#set text(size: 10.5pt, lang: "zh")
#set par(leading: 0.9em)

// 小节标题：加粗文字下加一条分隔线。
#let section(title) = {
  v(0.9em)
  text(size: 12.5pt, weight: "bold")[#title]
  v(0.1em)
  line(length: 100%, stroke: 0.8pt + luma(140))
  v(0.1em)
}

// 一条经历：左侧机构与职务，右侧时间段。
#let entry(main, when) = grid(
  columns: (1fr, auto),
  align: (left, right),
  text(weight: "bold")[#main],
  text(fill: luma(120))[#when],
)

#grid(
  columns: (1fr, auto),
  align: (left, right),
  text(size: 22pt, weight: "bold")[姓名],
  text(size: 10pt)[电话：138-0000-0000\
    邮箱：`name@example.com`\
    城市：北京（可到岗时间）],
)

#section("教育背景")
#entry[*某某大学* 计算机科学与技术 · 本科][2020.09 – 2024.06]
- GPA：3.8 / 4.0（专业前 5%）
- 主修课程：数据结构、操作系统、编译原理、机器学习

#section("工作经历")
#entry[*某某科技有限公司* 软件工程师][2024.07 – 至今]
- 负责编辑器内核的性能优化，冷启动时间缩短 40%
- 搭建自动化测试流水线，回归测试时长从 2 小时降到 20 分钟

#entry[*某某实验室* 研究实习生][2023.06 – 2023.12]
- 参与文档解析系统研发，撰写技术方案与实验报告

#section("项目经历")
#entry[*个人项目：基于 Typst 的写作工具* Rust / GPUI][2025.01 – 至今]
- 实现进程内编译、实时预览与双向跳转，开源发布

#section("技能")
- 语言：Rust、C++、Python；工具：Git、CI、性能剖析
- 语言能力：英语（CET-6）、普通话

// 简历宜控制在一页：内容超出时优先删减次要条目。
