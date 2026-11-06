wasmtime::component::bindgen!({
    path: "wit",
    world: "plugin",
    imports: {
        // A program that outlives the call's deadline stops the plugin.
        "perilune:plugin/host.run": trappable,
    },
});
