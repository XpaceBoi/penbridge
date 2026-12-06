import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const swPath = path.resolve(__dirname, "../sw.js");

test("service worker uses penbridge-v2, deletes old caches, and fetches with cache: no-store", async () => {
  const source = fs.readFileSync(swPath, "utf8");
  const listeners = new Map();
  const fetchCalls = [];
  const deletedCaches = [];
  const putEntries = [];
  let skipWaitingCalled = false;
  let claimed = false;

  const mockCache = {
    async put(req, res) {
      putEntries.push({ req, res });
    },
  };

  const sandbox = {
    self: {
      addEventListener(type, fn) {
        listeners.set(type, fn);
      },
      skipWaiting() {
        skipWaitingCalled = true;
      },
      clients: {
        async claim() {
          claimed = true;
        },
      },
    },
    caches: {
      async open(name) {
        assert.equal(name, "penbridge-v2");
        return mockCache;
      },
      async keys() {
        return ["penbridge-v1", "penbridge-v2"];
      },
      async delete(name) {
        deletedCaches.push(name);
        return true;
      },
      async match() {
        return { ok: true, fromCache: true };
      },
    },
    async fetch(req, opts) {
      fetchCalls.push({ req, opts });
      return {
        ok: true,
        clone() {
          return { cloned: true };
        },
      };
    },
  };

  vm.runInNewContext(source, sandbox);

  let installPromise;
  listeners.get("install")({ waitUntil: (p) => (installPromise = p) });
  await installPromise;
  assert.equal(skipWaitingCalled, true);
  assert.ok(fetchCalls.length > 0);
  assert.ok(fetchCalls.every((c) => c.opts?.cache === "no-store"));

  let activatePromise;
  listeners.get("activate")({ waitUntil: (p) => (activatePromise = p) });
  await activatePromise;
  assert.deepEqual(deletedCaches, ["penbridge-v1"]);
  assert.equal(claimed, true);

  fetchCalls.length = 0;
  let fetchPromise;
  listeners.get("fetch")({
    request: { method: "GET", url: "https://host/src/app.js", cache: "default", mode: "same-origin" },
    respondWith: (p) => (fetchPromise = p),
  });
  const res = await fetchPromise;
  assert.equal(res.ok, true);
  assert.equal(fetchCalls.length, 1);
  assert.equal(fetchCalls[0].opts?.cache, "no-store");
});
