CARGO ?= cargo
BASELINE ?= target/baseline.json
SOAK ?= target/soak.json
FUZZ ?= frames
FUZZ_SECONDS ?= 60
FUZZ_SEED ?= 1
FUZZ_CORPUS ?= krabb-fuzz/corpus/$(FUZZ)
SOAK_MINUTES ?= 30
JOBS ?= 2
COVERAGE_PROFILE ?= full
BASE ?= origin/main
comma := ,
.DEFAULT_GOAL := all
.PHONY: all help install hooks precommit fmt spacing clippy check test coverage build release \
        bump metrics baseline soak fuzz ci revloop secloop testloop contribloop loops gate \
        reference

all: build
	$(MAKE) install

help:
	@printf '%s\n' 'Krabb development targets:'
	@printf '%s\n' '  all       Build the workspace, then install the CLI and daemon (default)'
	@printf '%s\n' '  install   Install the krabb and krabb-daemon binaries only'
	@printf '%s\n' '  hooks     Install Lefthook git hooks'
	@printf '%s\n' '  precommit Fast gate on changes since BASE: format, spacing, Clippy, tests'
	@printf '%s\n' '  fmt       Check Rust, JavaScript, and Python formatting and spacing'
	@printf '%s\n' '  spacing   Apply code block spacing'
	@printf '%s\n' '  clippy    Run Clippy with warnings denied'
	@printf '%s\n' '  check     Type-check the workspace'
	@printf '%s\n' '  test      Run all workspace tests without stopping at the first failure'
	@printf '%s\n' '  coverage  Run all package tests and coverage gates, then summarize failures'
	@printf '%s\n' '  build     Build the debug workspace'
	@printf '%s\n' '  release   Build optimized binaries'
	@printf '%s\n' '  bump      Plan and apply release version bumps (BUMP_ARGS=--unstable,tools)'
	@printf '%s\n' '  metrics   Report source and test counts'
	@printf '%s\n' '  reference Rewrite krabb-docs/reference.md from the CLI'
	@printf '%s\n' '  baseline  Measure the reference load in release mode (BASELINE=report path)'
	@printf '%s\n' '  soak      Run the load against a local model (SOAK_URL, SOAK_MODEL, SOAK_MINUTES)'
	@printf '%s\n' '  fuzz      Fuzz one target with cargo-fuzz (FUZZ, FUZZ_SECONDS, FUZZ_SEED, FUZZ_CORPUS)'
	@printf '%s\n' '  ci        Run local preflight, then the non-release CI pipeline with act'
	@printf '%s\n' '  revloop   Run independent reviews until verified clean'
	@printf '%s\n' '  secloop   Audit and remediate validated security weaknesses'
	@printf '%s\n' '  testloop  Protect behavioral contracts and repair confirmed flaky tests'
	@printf '%s\n' '  contribloop  Commit, open a PR, and repair until CI is green'
	@printf '%s\n' '  loops     Check loop scripts and Markdown links, then run loop fixtures'
	@printf '%s\n' '  gate      Run the complete local quality gate: every check, test, and coverage gate'

install:
	$(CARGO) install --path krabb --locked --force
	$(CARGO) install --path krabb-daemon --locked --force

hooks:
	lefthook install

fmt:
	$(CARGO) fmt --all --check
	bash krabb-scripts/spacing.sh --check

spacing:
	bash krabb-scripts/spacing.sh

clippy:
	CARGO_BUILD_JOBS=$(JOBS) $(CARGO) clippy --workspace --all-targets --locked -- -D warnings

check:
	CARGO_BUILD_JOBS=$(JOBS) $(CARGO) check --workspace --locked

test:
	CARGO_BUILD_JOBS=$(JOBS) bash krabb-scripts/scratch.sh $(CARGO) test --workspace --no-fail-fast --locked

coverage:
	python3 -B -m unittest discover -s krabb-scripts/tests -p '*.py' -v
	CARGO_BUILD_JOBS=$(JOBS) bash krabb-scripts/scratch.sh bash krabb-scripts/coverage.sh "$(COVERAGE_PROFILE)"

build:
	CARGO_BUILD_JOBS=$(JOBS) $(CARGO) build --workspace --locked

release:
	CARGO_BUILD_JOBS=$(JOBS) $(CARGO) build --workspace --release --locked

bump:
	python3 -B krabb-scripts/bump.py $(subst $(comma), ,$(BUMP_ARGS))

metrics:
	bash krabb-scripts/metrics.sh

baseline:
	CARGO_BUILD_JOBS=$(JOBS) KRABB_BASELINE="$(abspath $(BASELINE))" $(CARGO) test --release \
		--locked -p krabb-runtime-zmmzf54v --test baseline

soak:
	@test -n "$(SOAK_URL)" && test -n "$(SOAK_MODEL)" \
		|| { printf '%s\n' 'Set SOAK_URL and SOAK_MODEL, such as SOAK_URL=http://127.0.0.1:11434/v1.' >&2; exit 2; }
	CARGO_BUILD_JOBS=$(JOBS) KRABB_BASELINE="$(abspath $(SOAK))" KRABB_SOAK_MODEL="$(SOAK_URL)" \
		KRABB_SOAK_MODEL_NAME="$(SOAK_MODEL)" KRABB_SOAK_MINUTES="$(SOAK_MINUTES)" \
		$(CARGO) test --release --locked -p krabb-runtime-zmmzf54v --test baseline

# The same versions Krabb ships are fuzzed, and new inputs go in the first folder, so the seeds
# stay the ones chosen by hand.
fuzz:
	cp Cargo.lock krabb-fuzz/Cargo.lock
	mkdir -p $(FUZZ_CORPUS)
	CARGO_BUILD_JOBS=$(JOBS) $(CARGO) fuzz run --fuzz-dir krabb-fuzz --sanitizer none $(FUZZ) \
		$(FUZZ_CORPUS) krabb-fuzz/seeds/$(FUZZ) -- \
		-seed=$(FUZZ_SEED) -max_total_time=$(FUZZ_SECONDS) -max_len=16384 -timeout=20

ci:
	bash krabb-ci/ci.sh

revloop:
	bash krabb-loops/revloop.sh $(subst $(comma), ,$(REVLOOP_ARGS))

secloop:
	bash krabb-loops/secloop.sh $(subst $(comma), ,$(SECLOOP_ARGS))

testloop:
	bash krabb-loops/testloop.sh $(subst $(comma), ,$(TESTLOOP_ARGS))

contribloop:
	bash krabb-loops/contribloop.sh $(subst $(comma), ,$(CONTRIBLOOP_ARGS))

loops:
	bash krabb-loops/lib/syntax.sh "$(CURDIR)"
	python3 -B krabb-scripts/links.py
	python3 -B -m unittest discover -s krabb-loops/tests -p '*.py' -v
	python3 -B -m unittest discover -s krabb-scripts/tests -p '*.py'

precommit:
	CARGO_BUILD_JOBS=$(JOBS) bash krabb-scripts/precommit.sh $(BASE)

# The test that checks the page writes it instead when KRABB_REFERENCE is set.
reference:
	KRABB_REFERENCE=1 CARGO_BUILD_JOBS=$(JOBS) $(CARGO) test -p krabb-runtime-zmmzf54v --lib --locked \
		-- --exact reference::tests::the_command_reference_matches_the_cli

gate: fmt loops clippy check test coverage build metrics
