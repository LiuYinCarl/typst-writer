# 常用命令的一键入口。与 CI 共用的完整逻辑放在 scripts/ 下（coverage.sh、
# smoke.sh），这里只做薄封装，避免两份逻辑漂移。约定详见 AGENTS.md。

.PHONY: help build release run check fmt fmt-check clippy test coverage gate \
        deps-dup deps-deny deps-update smoke clean bench perf-full agent-docs

help: ## 列出全部指令
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  make %-12s %s\n", $$1, $$2}'

build: ## 编译 debug 版
	cargo build --workspace

release: ## 编译 release 版（产出 target/release/typst-writer）
	cargo build --release -p tw-app

run: ## 启动应用（可带文档：make run ARGS=path/to/doc.typ）
	cargo run -q -p tw-app --bin typst-writer -- $(ARGS)

check: ## 快速类型检查（不产物）
	cargo check --workspace

fmt: ## 自动格式化
	cargo fmt --all

fmt-check: ## 格式门禁
	cargo fmt --all -- --check

clippy: ## lint 门禁（-D warnings）
	cargo clippy --workspace --all-targets -- -D warnings

test: ## 全部测试
	cargo test --workspace

coverage: ## 覆盖率门禁（library crates 阈值 85，详见 scripts/coverage.sh）
	scripts/coverage.sh

bench: ## 性能测试套件（release，预算门禁；ARGS 可传 --full / --json / --baseline）
	scripts/bench.sh $(ARGS)

perf-full: ## 性能测试套件全量（含 1MB 大文档压力场景）
	scripts/bench.sh --full

agent-docs: ## 重新生成 docs/agent-commands.md（agent 命令快照的基准）
	TW_AGENT_DOCS_WRITE=1 cargo test -p tw-app --test ui_render agent_docs

gate: ## 完整门禁链（fmt-check + clippy + test + coverage + deps-deny，需 cargo-deny）
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace
	scripts/coverage.sh
	$(MAKE) deps-deny

deps-dup: ## 盘点依赖图中的多版本 crate（重复版本清单）
	@echo "依赖图中的多版本 crate（版本数 排序）："
	@cargo tree -d 2>/dev/null | grep -E '^[a-zA-Z0-9_-]+ v[0-9]' | \
		awk '{print $$1}' | sort | uniq -c | sort -rn | head -30
	@echo ""
	@echo "关键依赖的版本（typst/gpui/ropey 为 = 精确锁定，lsp-types 为语义化约束）："
	@cargo tree 2>/dev/null | grep -oE '(typst|gpui[a-z_-]*|ropey|lsp-types) v[0-9.]+' | \
		sort -u || true

deps-deny: ## cargo-deny 依赖政策检查（需 cargo-deny，见 deny.toml）
	cargo deny check

deps-update: ## 升级依赖并复跑关键门禁（typst/gpui 家族受 = 精确锁保护，不会被升级）
	cargo update
	$(MAKE) deps-dup
	$(MAKE) gate

smoke: ## 构建并冒烟启动应用（默认 6 秒，SECONDS=15 可改）
	bash scripts/smoke.sh $(SECONDS)

clean: ## 清理构建产物
	cargo clean
