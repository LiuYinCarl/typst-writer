// 信件模板：抬头、称呼、正文与落款，日期自动取当天，适合正式书信与申请函。
#set page(paper: "a4", margin: 2.5cm)
#set text(size: 11pt, lang: "zh")
#set par(justify: true, leading: 1.2em)

#align(right)[#datetime.today().display("[year] 年 [month] 月 [day] 日")]

#v(0.8cm)

收信人：姓名\
单位与部门\
地址

#v(0.8cm)

尊敬的姓名先生/女士：

#h(2em)冒段正文：说明写信目的与背景，请把本段替换为实际内容。此信就……事宜与您沟通，望予以支持。

#h(2em)正文第二段：展开具体事项、安排或请求，如有条目可用列表列出。

- 事项一：……
- 事项二：……

#h(2em)结尾段：表达感谢与期待回复。

#v(1.2cm)

#align(right)[
  此致

  敬礼！
]

#v(0.6cm)
#align(right)[
  写信人：姓名\
  联系方式：138-0000-0000
]
