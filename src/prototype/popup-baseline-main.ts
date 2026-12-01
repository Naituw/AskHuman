import { installBaselineMock } from "./popup-baseline-mock";

const now = Date.UTC(2026, 11, 1, 6, 30);
const NativeDate = Date;
// Keep the epoch stable and time moving. Vue orders DOM listeners against Date.now().
const clock = () => now + Math.floor(performance.now());
globalThis.Date = new Proxy(NativeDate, {
  apply: () => new NativeDate(clock()).toString(),
  construct: (target, args, constructor) =>
    Reflect.construct(target, args.length ? args : [clock()], constructor),
  get: (target, key, receiver) => key === "now" ? clock : Reflect.get(target, key, receiver),
});

const url = new URL(location.href);
const params = url.searchParams;
const host = params.get("host") ?? "standalone";
const theme = params.get("theme") ?? "light";
const lang = params.get("lang") ?? "zh";
const form = params.get("form") ?? "question";
if (host !== "standalone" && host !== "inbox") throw new Error(`Unknown popup host: ${host}`);
if (theme !== "light" && theme !== "dark") throw new Error(`Unknown popup theme: ${theme}`);
if (lang !== "zh" && lang !== "en") throw new Error(`Unknown popup language: ${lang}`);

installBaselineMock(form, theme, lang, now - 3 * 60_000, params.get("scenario"));

// Use the product entry point so the standalone view receives no scope, just like its native window.
params.set("view", host === "inbox" ? "popup-inbox" : "popup");
params.set("effect", "solid");
history.replaceState(null, "", url);
void import("../main");
