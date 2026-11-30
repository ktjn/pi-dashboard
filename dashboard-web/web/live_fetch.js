"use strict";
// Minimal fetch bridge for the wasm playground (miniquad plugin).
// Exposes pd_fetch_start/status/len/read/cancel to dashboard-web's `live` module.
(function () {
    const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
    const TIMEOUT_MS = 10000;
    const requests = new Map();
    let next_id = 1;

    async function readCapped(reader, maxBytes) {
        let total = 0;
        const chunks = [];
        for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            total += value.byteLength;
            if (total > maxBytes) {
                await reader.cancel();
                throw new Error("response exceeded " + maxBytes + " bytes");
            }
            chunks.push(value);
        }
        const out = new Uint8Array(total);
        let offset = 0;
        for (const chunk of chunks) {
            out.set(chunk, offset);
            offset += chunk.byteLength;
        }
        return out.buffer;
    }

    function pd_fetch_start(ptr, len) {
        ptr >>>= 0;
        len >>>= 0;
        const url = new TextDecoder().decode(new Uint8Array(wasm_memory.buffer, ptr, len));
        const id = next_id++;
        const controller = new AbortController();
        const timeout = setTimeout(() => controller.abort(), TIMEOUT_MS);
        const entry = { status: 0, bytes: null, controller };
        requests.set(id, entry);
        fetch(url, { cache: "no-store", credentials: "omit", signal: controller.signal })
            .then((response) => {
                if (!response.ok) throw new Error("HTTP " + response.status);
                const contentLength = Number(response.headers.get("content-length"));
                if (contentLength > MAX_RESPONSE_BYTES) {
                    throw new Error("response too large: " + contentLength);
                }
                if (!response.body) return response.arrayBuffer();
                return readCapped(response.body.getReader(), MAX_RESPONSE_BYTES);
            })
            .then((buffer) => {
                entry.bytes = new Uint8Array(buffer);
                entry.status = 1;
            })
            .catch((error) => {
                console.warn("live fetch failed:", url, error);
                entry.status = -1;
            })
            .finally(() => clearTimeout(timeout));
        return id;
    }

    // 0 = pending, 1 = done, -1 = failed.
    function pd_fetch_status(id) {
        const entry = requests.get(id >>> 0);
        return entry ? entry.status : -1;
    }

    function pd_fetch_len(id) {
        const entry = requests.get(id >>> 0);
        return entry && entry.bytes ? entry.bytes.length : 0;
    }

    // Copies the body into wasm memory and releases the request.
    function pd_fetch_read(id, ptr, cap) {
        id >>>= 0;
        ptr >>>= 0;
        cap >>>= 0;
        const entry = requests.get(id);
        requests.delete(id);
        if (!entry || !entry.bytes) return 0;
        const n = Math.min(cap, entry.bytes.length);
        new Uint8Array(wasm_memory.buffer, ptr, n).set(entry.bytes.subarray(0, n));
        return n;
    }

    // Aborts an in-flight request and releases it without reading the body.
    function pd_fetch_cancel(id) {
        id >>>= 0;
        const entry = requests.get(id);
        requests.delete(id);
        entry?.controller.abort();
    }

    miniquad_add_plugin({
        register_plugin: function (importObject) {
            importObject.env.pd_fetch_start = pd_fetch_start;
            importObject.env.pd_fetch_status = pd_fetch_status;
            importObject.env.pd_fetch_len = pd_fetch_len;
            importObject.env.pd_fetch_read = pd_fetch_read;
            importObject.env.pd_fetch_cancel = pd_fetch_cancel;
        },
        on_init: function () {},
        version: 1,
        name: "pd_live_fetch",
    });
})();
