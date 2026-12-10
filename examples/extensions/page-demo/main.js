// Reports what an extension page can and cannot do, as JSON in its title, for the engine test to read.
import { greet } from "./lib/util.js";

const target = new URL(location.href).searchParams;
const other = target.get("other");
const attempt = async (work) => {
    try {
        return await work();
    } catch (error) {
        return "blocked:" + error.name;
    }
};
const loaded = (element) => new Promise((resolve) => {
    element.addEventListener("load", () => resolve("loaded"));
    element.addEventListener("error", () => resolve("error"));
});

// Images decode asynchronously, so wait for them before reading their size.
await Promise.all([...document.images].map((image) => image.complete ? 0 : loaded(image)));

const report = {
    origin: location.origin,
    secure: isSecureContext,
    module: greet("page"),
    color: getComputedStyle(document.getElementById("box")).color,
    logo: document.getElementById("logo").complete && document.getElementById("logo").naturalWidth > 0,
    picture: document.getElementById("picture").complete && document.getElementById("picture").naturalWidth > 0,
    inline: window.inlineRan === true,
    eval: await attempt(() => String(eval("1 + 1"))),
    sameExtensionFetch: await attempt(async () => (await fetch("public/hello.txt")).text()),
    privateFetch: await attempt(async () => (await fetch("private/secret.txt")).status),
    storage: await attempt(() => {
        localStorage.setItem("demo", "stored");
        return localStorage.getItem("demo");
    }),
    bigBytes: await attempt(async () => (await (await fetch("public/big.bin")).arrayBuffer()).byteLength),
    probes: Object.fromEntries(await Promise.all((target.get("probe") || "").split(",").filter(Boolean).map(
        async (path) => [path, await attempt(async () => (await fetch(path)).status)]))),
    otherExtension: other ? await attempt(async () => (await fetch(other)).status) : "skipped",
};

// A script from a website must not load: the extension page policy allows only the extension's own code.
const remote = document.createElement("script");
remote.src = target.get("remote") || "about:blank";
const remoteOutcome = loaded(remote);
document.body.append(remote);
report.remoteScript = target.get("remote") ? await remoteOutcome : "skipped";

document.title = "RESULT:" + JSON.stringify(report);
if (target.get("inflight")) {
    // Requests keep going one after another, so one is always in flight until the extension is stopped.
    for (let count = 1; ; count++) {
        await (await fetch("public/big.bin")).arrayBuffer();
        document.title = "INFLIGHT:" + count;
    }
}
if (target.get("go")) {
    location.href = "second.html";
    await new Promise(() => {});
}
let ticks = 0;
setInterval(() => { document.title = "TICK:" + (++ticks); }, 25);
