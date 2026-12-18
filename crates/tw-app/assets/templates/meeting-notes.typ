// 会议笔记：主题、出席、议题与决议列表，适合周会、评审与项目例会记录。
#set page(paper: "a4", margin: 2.2cm, numbering: "1")
#set text(size: 11pt, lang: "zh")

#align(center, text(size: 18pt, weight: "bold")[会议主题：……])

#v(0.4cm)

#table(
  columns: (auto, 1fr),
  stroke: none,
  inset: (y: 4pt),
  align: (right, left),
  [*时间*], [#datetime.today().display("[year]-[month]-[day] 10:00 – 11:00")],
  [*地点*], [会议室 A / 线上会议],
  [*出席*], [张三、李四、王五],
  [*缺席*], [(无)],
  [*记录*], [会议记录人],
)

#v(0.2cm)
#line(length: 100%, stroke: 1pt)

= 议题
== 议题一：……
- 讨论要点一：……
- 讨论要点二：……

== 议题二：……
- 讨论要点：……

= 决议
+ 决定：……
+ 决定：……

= 待办事项
#table(
  columns: (auto, 1fr, auto),
  align: (center, left, center),
  [*负责人*], [*事项*], [*截止*],
  [张三], [完成……并同步结论], [本周五],
  [李四], [跟进……], [下周三],
)
