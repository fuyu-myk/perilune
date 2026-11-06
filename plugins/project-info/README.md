# project-info

A Perilune plugin that shows the name and version of the project in the current
directory, read from `Cargo.toml` or else `package.json`. It adds the prompt segment
`$project-info.project` and the command `peri plugin run project-info describe`.
It asks only to read the current directory.

Build and install it:

```sh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/project_info.wasm .
peri plugin install .
```
