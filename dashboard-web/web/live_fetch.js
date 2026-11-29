"use strict";
// Minimal fetch bridge for the wasm playground (miniquad plugin).
// Exposes pd_fetch_start/status/len/read to dashboard-web's `live` module.
(function () {
    const requests = new Map();
    let next_id = 1;

    function pd_fetch_start(ptr, len) {
        const url = new TextDecoder().decode(new Uint8Array(wasm_memory.buffer, ptr, len));
        const id = next_id++;
        const entry = { status: 0, bytes: null };
        requests.set(id, entry);
        fetch(url, { cache: "no-store" })
            .then((response) => {
                if (!response.ok) throw new Error("HTTP " + response.status);
                return response.arrayBuffer();
            })
            .then((buffer) => {
                entry.bytes = new Uint8Array(buffer);
                entry.status = 1;
            })
            .catch((error) => {
                console.warn("live fetch failed:", url, error);
                entry.status = -1;
            });
        return id;
    }

    // 0 = pending, 1 = done, -1 = failed.
    function pd_fetch_status(id) {
        const entry = requests.get(id);
        return entry ? entry.status : -1;
    }

    function pd_fetch_len(id) {
        const entry = requests.get(id);
        return entry && entry.bytes ? entry.bytes.length : 0;
    }

    // Copies the body into wasm memory and releases the request.
    function pd_fetch_read(id, ptr, cap) {
        const entry = requests.get(id);
        requests.delete(id);
        if (!entry || !entry.bytes) return 0;
        const n = Math.min(cap, entry.bytes.length);
        new Uint8Array(wasm_memory.buffer, ptr, n).set(entry.bytes.subarray(0, n));
        return n;
    }

    miniquad_add_plugin({
        register_plugin: function (importObject) {
            importObject.env.pd_fetch_start = pd_fetch_start;
            importObject.env.pd_fetch_status = pd_fetch_status;
            importObject.env.pd_fetch_len = pd_fetch_len;
            importObject.env.pd_fetch_read = pd_fetch_read;
        },
        on_init: function () {},
        version: 1,
        name: "pd_live_fetch",
    });
})();
