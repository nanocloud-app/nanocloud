# NanoCloud

A minimal, fast, self-hosted file manager for Raspberry Pi and home servers.

> [!IMPORTANT]
> **v4 is under active development** on the `v4_development` branch. It is a
> rewrite in Rust + SQLite that ships as a single binary or a single Docker
> container, and it adds multi-user authentication.
>
> - The current stable release is **v3.4.0** (PHP). Its code and documentation
>   live in [`legacy/`](legacy/README.md).
> - The v4 design is described in [`requirements.md`](requirements.md),
>   [`stack.md`](stack.md) and [`project_structure.md`](project_structure.md).
>   Progress is tracked in [`plan.md`](plan.md).

## Building v4 (development)

```sh
cargo run -- serve          # starts on http://localhost:8080 with ./data
cargo test                  # runs the test suite
```

## License

MIT — see [LICENSE](LICENSE).
