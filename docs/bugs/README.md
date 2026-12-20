# docs/bugs/ — bug 证据材料

每个 issue 一个目录，目录名固定 `<日期>-<短名>`（例 `2026-09-21-export-crash/`），
由 `bug-new.sh` 生成，不要手起名字——issue 正文里的相对路径链接依赖目录名，
建立后改名会断。流程总约定见 `docs/bug-workflow.md`；本文件只讲证据目录本身。

## 目录内布局

```
2026-09-21-export-crash/
  evidence.md     存档索引（bug-new.sh 生成）：复现结论、证据清单、疑似模块，
                  首行 issue: （立案后补编号与链接）
  issue-body.md   issue 正文原文（与 gh issue create --body-file 用的是同一份）
  其余按需要      截图、日志、触发数据直接放目录下，文件名带序号（01-xxx.png）
```

- **立案后把 issue 编号与链接回填进 `evidence.md` 首行**——`grep -r "issue:" docs/bugs`
  就能从任意目录反查 issue，这是关闭多年后检索存档的唯一通道。
- 截图裁到关键区域；大文件不直接入库，截关键帧即可。
- 关闭后材料保留作存档，不清理、不归并目录。
