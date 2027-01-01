"use strict";

const ui = Object.fromEntries([...document.querySelectorAll("[id]")].map(el => [el.id, el]));
let key = location.hash.slice(1);
history.replaceState(null, "", "/");
const abort = new AbortController();
let session, selected = [], received = [], ended = false, reviewTimer;
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const bytes = value => {
    const units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let i = 0;
    while (value >= 1024 && i < units.length - 1) { value /= 1024; i++; }
    return `${value.toFixed(i ? 1 : 0)} ${units[i]}`;
};

function show(step, title, detail) {
    ui.step.textContent = step;
    ui.title.textContent = title;
    ui.detail.textContent = detail;
    ui.error.hidden = true;
}

function action(label, fn) {
    ui.action.hidden = !fn;
    ui.action.disabled = !fn;
    ui.action.textContent = label;
    ui.action.onclick = async () => {
        stopReview();
        action("", null);
        try { await fn(); }
        catch (error) { endSession(error); }
    };
}

function stopReview() {
    clearTimeout(reviewTimer);
    reviewTimer = undefined;
    ui.remaining.hidden = true;
}

function watchReview() {
    async function refresh() {
        try {
            const { ms } = await post("/remaining");
            if (reviewTimer === undefined) return;
            ui.remaining.textContent = `Review within ${Math.ceil(ms / 1000)} seconds.`;
            ui.remaining.hidden = false;
            reviewTimer = setTimeout(refresh, Math.min(5000, ms));
        } catch (error) {
            if (reviewTimer !== undefined) endSession(error);
        }
    }
    reviewTimer = setTimeout(refresh, 0);
}

function endSession(error) {
    if (ended) return;
    ended = true;
    stopReview();
    abort.abort();
    if (session && key) {
        fetch("/cancel", {
            method: "POST", keepalive: true, credentials: "omit", redirect: "error",
            headers: { Authorization: `Bearer ${key}` }
        }).catch(() => {});
    }
    key = "";
    selected = [];
    received = [];
    ui.text.value = ui.code.textContent = "";
    ui.list.replaceChildren();
    action("", null);
    ui.comparison.hidden = ui.meter.hidden = ui.controls.hidden = ui.picker.hidden = ui.manifest.hidden = true;
    show("Session closed", error ? "Transfer stopped" : "Cancelled",
        "Check both devices before retrying. Create a fresh invitation in Relay to reconnect.");
    if (error) {
        ui.error.hidden = false;
        ui.error.textContent = error instanceof TypeError ? "Connection lost. Keep both devices on the same Wi-Fi." : error.message;
    }
}

async function post(path, body, headers = {}) {
    const response = await fetch(path, {
        method: "POST", credentials: "omit", redirect: "error", signal: abort.signal, body,
        headers: { ...headers, Authorization: `Bearer ${key}` }
    });
    if (response.status === 403) {
        if (path === "/status") acknowledge();
        throw new Error("The invitation or transfer was declined.");
    }
    if (response.status === 410) throw new Error("This invitation has already been used.");
    if (!response.ok) throw new Error("Relay could not accept this request. Check the Activity page on the PC.");
    // Consume even the small acknowledgements before reusing a connection.
    if (path.startsWith("/read/")) return response;
    return response.json();
}

function acknowledge() {
    fetch("/ack", {
        method: "POST", keepalive: true, credentials: "omit", redirect: "error",
        headers: { Authorization: `Bearer ${key}` }
    }).catch(() => {});
    key = "";
}

async function approval() {
    while (!ended) {
        const response = await post("/status");
        if (response) return response;
        await wait(600);
    }
    throw new Error("Cancelled");
}

function list(items, files) {
    ui.list.replaceChildren();
    ui.manifest.hidden = items.length === 0;
    const total = items.reduce((n, f) => n + f.bytes, 0);
    ui.summary.textContent = `${items.length} ${items.length === 1 ? "file" : "files"} · ${bytes(total)}`;
    items.forEach((item, i) => {
        const row = document.createElement("li");
        const name = document.createElement(files ? "a" : "span");
        name.textContent = item.parts.join("/");
        if (files) {
            name.download = files[i].name;
            name.href = URL.createObjectURL(files[i]);
        }
        const size = document.createElement("small");
        size.textContent = bytes(item.bytes);
        row.append(name, size);
        ui.list.append(row);
    });
}

function selection(files) {
    selected = files;
    const items = files.map(f => ({ parts: (f.webkitRelativePath || f.name).split("/"), bytes: f.size }));
    list(items);
    const body = JSON.stringify(items);
    const valid = items.length <= session.maxFiles && new Blob([body]).size <= session.maxManifest;
    ui.error.hidden = valid;
    ui.error.textContent = "Select fewer files or shorter names.";
    action("Send file list for approval", valid && items.length ? async () => {
        ui.picker.hidden = true;
        show("Review", "Waiting for the PC", "Confirm the code, names and sizes in Relay to start receiving.");
        await post("/offer", body);
        await approval();
        await transfer(items);
    } : null);
}

for (const picker of [ui.files, ui.folder]) {
    picker.onchange = () => {
        if (!picker.files.length) return;
        ui.text.value = "";
        selection([...picker.files]);
        picker.value = "";
    };
}
ui.folders.hidden = !("webkitdirectory" in ui.folder);
ui.text.oninput = () => selection(ui.text.value ? [new File([ui.text.value], "Shared text.txt")] : []);

async function digest(data) {
    const hash = await crypto.subtle.digest("SHA-256", data);
    return Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, "0")).join("");
}

function fileType(name) {
    const types = {
        jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp",
        heic: "image/heic", mp4: "video/mp4", mov: "video/quicktime", mp3: "audio/mpeg",
        pdf: "application/pdf", txt: "text/plain"
    };
    const ext = name.split(".").pop().toLowerCase();
    return Object.hasOwn(types, ext) ? types[ext] : "application/octet-stream";
}

async function transfer(items) {
    const total = items.reduce((n, f) => n + f.bytes, 0);
    ui.comparison.hidden = true;
    ui.meter.hidden = false;
    let done = 0, seq = 0;
    show("Transferring", session.receive ? "Receiving files" : "Sending files",
        "Keep both screens open. Relay verifies each block as it arrives.");
    for (const [i, item] of items.entries()) {
        const blocks = [];
        for (let offset = 0; offset < item.bytes; offset += session.block) {
            const size = Math.min(session.block, item.bytes - offset);
            if (session.receive) {
                const response = await post(`/read/${seq}`);
                const block = await response.arrayBuffer();
                if (block.byteLength !== size || await digest(block) !== response.headers.get("x-relay-sha256"))
                    throw new Error("A block did not match the PC's copy.");
                blocks.push(new Blob([block]));
            } else {
                const block = await selected[i].slice(offset, offset + size).arrayBuffer();
                await post(`/write/${seq}`, block, { "X-Relay-SHA256": await digest(block) });
            }
            seq++;
            done += size;
            ui.progress.value = done / total;
            ui.amount.textContent = `${i + 1} of ${items.length} · ${bytes(done)} of ${bytes(total)}`;
        }
        if (session.receive) {
            const name = item.parts.at(-1);
            received.push(new File(blocks, name, { type: fileType(name) }));
        }
    }
    const receipt = await post("/finish");
    if (!receipt.complete) throw new Error("No receipt. Check the PC before retrying.");
    acknowledge();
    ended = true;
    selected = [];
    ui.text.value = "";
    ui.controls.hidden = ui.meter.hidden = true;
    if (session.receive) {
        show("Verified", "Ready to save", "Tap a file to save it. Save or share your files before closing this tab.");
        list(items, received);
        saveOptions(items);
    } else {
        show("Verified", "Saved on the PC", "Find your files in the new Relay folder. You can close this tab.");
    }
}

async function connect() {
    show("Pairing", "Connecting...", "Keep Relay open on the PC.");
    session = await post("/join");
    key = session.key;
    delete session.key;
    ui.cancel.hidden = ui.comparison.hidden = false;
    ui.code.textContent = session.code;
    if (!session.receive) {
        show("Step 1 of 2", "Send to the PC", "Check that the codes match first. Only the file list is shared until the PC accepts.");
        ui.picker.hidden = false;
        watchReview();
        return;
    }
    show("Step 1 of 2", "Check the code", "Compare with Relay on the PC. If the codes match, approve the offer there.");
    const { items } = await approval();
    list(items);
    show("Step 2 of 2", "Review the offer", "Receive all listed files only if you recognize the sender and both codes match.");
    watchReview();
    action("Receive files", async () => {
        await post("/accept");
        await transfer(items);
    });
}

ui.cancel.onclick = () => endSession();
window.addEventListener("pagehide", () => { if (!ended && session) endSession(); });
if (!/^[0-9a-f]{48}$/.test(key)) {
    endSession(new Error("Open the full private link or scan the QR code again."));
} else if (!window.isSecureContext || !window.crypto?.subtle) {
    endSession(new Error("This browser cannot verify files here. Use an HTTPS browser with Web Crypto support."));
} else {
    action("Connect", connect);
}

function saveOptions(items) {
    ui.received.hidden = false;
    if (navigator.share && navigator.canShare?.({ files: received })) {
        ui.share.hidden = false;
        ui.share.onclick = async () => {
            try { await navigator.share({ files: received }); }
            catch (error) {
                if (error.name !== "AbortError") ui.saved.textContent = "Sharing unavailable. Tap a file to save it instead.";
            }
        };
    } else {
        ui.handoff.textContent = "On Apple devices, save a file first, then choose Share > AirDrop in Files or Photos.";
    }
    if (received.length === 1 && received[0].type === "text/plain" && received[0].size <= session.block && navigator.clipboard) {
        ui.copy.hidden = false;
        ui.copy.onclick = async () => {
            try {
                await navigator.clipboard.writeText(await received[0].text());
                ui.saved.textContent = "Text copied.";
            } catch { ui.saved.textContent = "Clipboard unavailable. Save the text file instead."; }
        };
    }
    if (items.length > 1 || items[0].parts.length > 1) {
        ui.zip.hidden = false;
        ui.zip.onclick = async () => {
            ui.zip.disabled = true;
            ui.saved.textContent = "Preparing your ZIP...";
            try {
                const archive = await makeZip(items);
                const link = document.createElement("a");
                link.href = URL.createObjectURL(archive);
                link.download = "Relay.zip";
                link.textContent = "Download Relay.zip";
                ui.saved.replaceChildren(link);
                ui.zip.hidden = true;
                link.click();
            } catch {
                ui.zip.disabled = false;
                ui.saved.textContent = "Could not prepare a ZIP. Save the files individually.";
            }
        };
    }
}

// Stored ZIP entries retain folder paths without a compression library or a second network request.
async function makeZip(items) {
    const table = Uint32Array.from({ length: 256 }, (_, n) => {
        for (let i = 0; i < 8; i++) n = (n >>> 1) ^ (n & 1 ? 0xedb88320 : 0);
        return n;
    });
    const local = [], central = [];
    let offset = 0, centralSize = 0;
    for (const [i, item] of items.entries()) {
        const data = received[i];
        const name = new TextEncoder().encode(item.parts.join("/"));
        let crc = -1;
        for (let j = 0; j < data.size; j += session.block) {
            const part = new Uint8Array(await data.slice(j, j + session.block).arrayBuffer());
            for (const b of part) crc = (crc >>> 8) ^ table[(crc ^ b) & 255];
        }
        const header = new DataView(new ArrayBuffer(30));
        header.setUint32(0, 0x04034b50, true);
        header.setUint16(4, 20, true);
        header.setUint16(6, 0x0800, true);
        header.setUint16(12, 33, true);
        header.setUint32(14, ~crc, true);
        header.setUint32(18, data.size, true);
        header.setUint32(22, data.size, true);
        header.setUint16(26, name.length, true);
        local.push(header, name, data);
        const entry = new DataView(new ArrayBuffer(46));
        entry.setUint32(0, 0x02014b50, true);
        entry.setUint16(4, 20, true);
        new Uint8Array(entry.buffer).set(new Uint8Array(header.buffer, 4), 6);
        entry.setUint32(42, offset, true);
        central.push(entry, name);
        centralSize += 46 + name.length;
        offset += 30 + name.length + data.size;
    }
    const end = new DataView(new ArrayBuffer(22));
    end.setUint32(0, 0x06054b50, true);
    end.setUint16(8, items.length, true);
    end.setUint16(10, items.length, true);
    end.setUint32(12, centralSize, true);
    end.setUint32(16, offset, true);
    return new Blob([...local, ...central, end], { type: "application/zip" });
}
