.PHONY: check app run icon

check:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

# dist/my-capture.app
app:
	scripts/bundle.sh

run: app
	-pkill -x my-capture
	open dist/my-capture.app

icon:
	swift -O scripts/icon.swift
