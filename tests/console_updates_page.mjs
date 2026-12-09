import assert from "node:assert/strict";
import { test } from "node:test";
import { api, ApiError } from "../assets/console/js/core/api.js";
import { renderSettings } from "../assets/console/js/pages/settings/index.js";
import { flush, installFakeDom } from "./support/fake-dom.mjs";

const release = "https://github.com/waigoma/kotoyose/releases/tag/v2.4.1";
const click = (root, label) => root.all("button").find((button) => button.textContent === label).click();

async function mount(t, state = {}) {
  const { body } = installFakeDom();
  const view = {
    supported: true, supervised: true, running: { version: "2.4.0" },
    latest: { version: "v2.4.1", url: release }, phase: "available", running_turns: 0,
    ...state,
  };
  const calls = [];
  t.mock.timers.enable({ apis: ["setTimeout"] });
  t.mock.method(api, "hostUpdate", async () => {
    calls.push(["get"]);
    return { ...view };
  });
  for (const [name, phase] of [
    ["Check", "available"], ["Download", "downloading"], ["Apply", "waiting"], ["Cancel", "ready"],
  ]) {
    t.mock.method(api, `hostUpdate${name}`, async (...args) => {
      calls.push([name, ...args]);
      if (view.interrupting && (name === "Apply" || name === "Cancel")) {
        throw new ApiError(409, "The host update is busy.");
      }
      if (name === "Apply") view.interrupting = args[0];
      view.phase = phase;
    });
  }
  const cleanup = renderSettings(body, { rest: ["updates"], refreshHost: () => calls.push(["refresh"]) });
  t.after(cleanup);
  await flush();
  return { body, calls, view, cleanup, tick: async (ms = 1000) => { t.mock.timers.tick(ms); await flush(); } };
}

test("shows_running_and_latest_versions", async (t) => {
  const { body } = await mount(t, { checked_at: new Date(Date.now() - 180000).toISOString(), check_error: "Check unavailable" });
  assert.match(body.textContent, /Runningv2\.4\.0Latestv2\.4\.1Availablechecked 3 min ago/);
  assert.match(body.textContent, /GitHub Releases · waigoma\/kotoyose/);
  assert.equal(body.all("a").find((a) => a.textContent === "Release notes").getAttribute("href"), release);
  assert.equal(body.all("p").find((p) => p.textContent === "Check unavailable").className, "hint");
});

test("check_now_posts_check_and_rerenders", async (t) => {
  const { body, calls, view } = await mount(t, { phase: "idle", latest: null });
  view.latest = { version: "2.4.1", url: release };
  const check = api.hostUpdateCheck;
  const original = check.mock.calls.length;
  let finishCheck;
  check.mock.mockImplementationOnce(() => new Promise((resolve) => {
    finishCheck = () => { view.phase = "available"; resolve(); };
  }));
  const checking = click(body, "Check now");
  assert.match(body.textContent, /Checking…/);
  finishCheck();
  await checking;
  assert.equal(check.mock.calls.length, original + 1);
  assert.equal(calls.filter(([name]) => name === "refresh").length, 1);
  assert.match(body.textContent, /Update to v2\.4\.1/);
});

test("download_shows_progress_then_ready", async (t) => {
  const { body, calls, view, tick } = await mount(t, { progress: { bytes: 40, total: 100 } });
  await click(body, "Update to v2.4.1");
  assert.ok(calls.some(([name]) => name === "Download"));
  assert.equal(body.all("li")[0].getAttribute("aria-current"), "step");
  assert.equal(body.all("progress")[0].getAttribute("value"), "40");
  assert.equal(body.all("progress")[0].getAttribute("max"), "100");
  view.phase = "ready";
  await tick();
  assert.equal(body.all("progress").length, 0);
  const verify = body.all("li")[0];
  assert.match(verify.textContent, /Download and verify ✓/);
  assert.equal(verify.all("span").find((span) => span.textContent.trim() === "✓").getAttribute("aria-hidden"), "true");
  assert.equal(verify.all("span").find((span) => span.className === "sr-only").textContent.trim(), "Completed");
  assert.equal(body.all("li")[1].getAttribute("aria-current"), "step");
  assert.match(body.textContent, /Restart now/);
});

test("ready_with_running_turns_offers_wait_or_interrupt", async (t) => {
  const { body, calls } = await mount(t, { phase: "ready", running_turns: 2 });
  assert.match(body.textContent, /2 turns are running\. Restart waits until they finish, or interrupt them now\./);
  assert.match(body.textContent, /Interrupt and restart/);
  await click(body, "Restart when idle");
  assert.deepEqual(calls.find(([name]) => name === "Apply"), ["Apply", false]);
});

test("waiting_offers_interrupt_and_cancel", async (t) => {
  const { body, calls } = await mount(t, { phase: "waiting", running_turns: 2 });
  assert.match(body.textContent, /Waiting for 2 turns to finish…/);
  assert.ok(body.all("button").some((button) => button.textContent === "Interrupt and restart"));
  await click(body, "Cancel");
  assert.ok(calls.some(([name]) => name === "Cancel"));
  assert.match(body.textContent, /Restart when idle/);
});

test("a stale interrupt action receives 409 and shows the interrupting state", async (t) => {
  const { body, view } = await mount(t, { phase: "waiting", running_turns: 2 });
  view.interrupting = true;
  await click(body, "Interrupt and restart");
  assert.match(body.textContent, /The host update is busy\./);
  assert.match(body.textContent, /Interrupting turns…/);
  assert.equal(body.all("button").length, 0);
});

test("installing has no buttons and a failed swap appears without a health probe", async (t) => {
  const fetch = t.mock.method(globalThis, "fetch", async () => assert.fail("Unexpected health probe"));
  const { body, view, tick } = await mount(t, { phase: "waiting" });
  view.phase = "installing";
  await tick();
  assert.match(body.textContent, /Installing the update…/);
  assert.equal(body.all("button").length, 0);
  api.hostUpdate.mock.mockImplementationOnce(async () => { throw new ApiError(0, "Temporary network failure"); });
  await tick();
  assert.match(body.textContent, /Installing the update…/);
  view.phase = "failed";
  view.error = "Could not install the host update.";
  await tick();
  assert.match(body.textContent, /Could not install the host update\./);
  assert.equal(fetch.mock.calls.length, 0);
});

test("ready_idle_offers_restart_now", async (t) => {
  const { body, calls } = await mount(t, { phase: "ready" });
  assert.deepEqual(body.all("button").map((b) => b.textContent), ["Restart now"]);
  await click(body, "Restart now");
  assert.deepEqual(calls.find(([name]) => name === "Apply"), ["Apply", false]);
});

test("restarting_polls_health_then_reloads", async (t) => {
  let reloads = 0;
  let probes = 0;
  t.mock.method(globalThis, "fetch", async (url, options) => {
    assert.equal(url, "/health");
    assert.equal(options.credentials, "omit");
    if (++probes === 2) throw new Error("Offline");
    return { ok: true };
  });
  globalThis.location = { reload: () => { reloads += 1; } };
  const { body, tick } = await mount(t, { phase: "restarting" });
  assert.match(body.textContent, /Restarting… the page reconnects by itself\./);
  assert.equal(reloads, 0);
  await tick();
  assert.equal(reloads, 0);
  await tick();
  assert.equal(reloads, 1);
});

test("restarting_reloads_when_health_reports_a_new_version", async (t) => {
  let reloads = 0;
  globalThis.location = { reload: () => { reloads += 1; } };
  const health = t.mock.method(globalThis, "fetch", async () => ({
    ok: true, json: async () => ({ version: "2.4.1" }),
  }));
  await mount(t, { phase: "restarting" });
  assert.equal(health.mock.calls.length, 1);
  assert.equal(reloads, 1);
});

test("waiting_reloads_if_the_host_has_already_restarted", async (t) => {
  let reloads = 0;
  globalThis.location = { reload: () => { reloads += 1; } };
  const { body, view, tick } = await mount(t, { phase: "waiting" });
  view.phase = "idle";
  await tick();
  assert.equal(reloads, 1);
  assert.match(body.textContent, /Waiting for/);
});

test("waiting_reloads_on_401_without_redirecting_to_sign_in_first", async (t) => {
  let reloads = 0;
  globalThis.location = { reload: () => { reloads += 1; } };
  const { tick } = await mount(t, { phase: "waiting" });
  api.hostUpdate.mock.mockImplementationOnce(async ({ redirectOnUnauthorized }) => {
    assert.equal(redirectOnUnauthorized, false);
    throw new ApiError(401, "Authentication required");
  });
  await tick();
  assert.equal(reloads, 1);
});

test("interrupt_and_restart_posts_while_a_poll_is_pending", async (t) => {
  const { body, calls, view, tick } = await mount(t, { phase: "waiting", running_turns: 2 });
  let finishPoll;
  let signal;
  api.hostUpdate.mock.mockImplementationOnce((options) => {
    signal = options.signal;
    return new Promise((resolve) => { finishPoll = resolve; });
  });
  await tick();
  await click(body, "Interrupt and restart");
  assert.deepEqual(calls.find(([name]) => name === "Apply"), ["Apply", true]);
  assert.equal(signal.aborted, true);
  finishPoll({ ...view, running_turns: 9 });
  await flush();
  assert.match(body.textContent, /Interrupting turns…/);
  assert.equal(body.all("button").length, 0);
});

test("restart_deadline_reloads_even_when_health_hangs", async (t) => {
  let reloads = 0;
  t.mock.method(globalThis, "fetch", () => new Promise(() => {}));
  const { tick } = await mount(t, { phase: "restarting" });
  globalThis.location = { reload: () => { reloads += 1; } };
  await tick(90000);
  assert.equal(reloads, 1);
});

test("leaving_the_page_stops_update_polling", async (t) => {
  const { calls, cleanup, tick } = await mount(t, { phase: "checking" });
  cleanup();
  await tick();
  assert.deepEqual(calls, [["get"]]);
});

test("busy_action_shows_the_conflict_and_refreshes_the_current_phase", async (t) => {
  const { body, view, tick } = await mount(t);
  api.hostUpdateDownload.mock.mockImplementation(async () => {
    view.phase = "downloading";
    throw new ApiError(409, "The host update is busy.");
  });
  await click(body, "Update to v2.4.1");
  assert.match(body.textContent, /The host update is busy\./);
  assert.equal(body.all("progress").length, 1);
  await tick();
  assert.doesNotMatch(body.textContent, /The host update is busy\./);
});

test("installed_unsupervised_asks_for_manual_restart", async (t) => {
  const { body, view, tick } = await mount(t, { phase: "installing", supervised: false });
  view.phase = "installed";
  await tick();
  assert.match(body.textContent, /Update installed\. Restart Kotoyose to finish\./);
  assert.equal(body.all("button").length, 0);
});

test("failed_shows_error_and_retry", async (t) => {
  const { body, calls } = await mount(t, { phase: "failed", error: "Verification failed." });
  assert.match(body.textContent, /Verification failed\./);
  assert.ok(!body.all("button").some((button) => button.textContent === "Check now"));
  await click(body, "Try again");
  assert.ok(calls.some(([name]) => name === "Check"));
  assert.match(body.textContent, /Update to v2\.4\.1/);
});

test("unsupported_platform_shows_release_link", async (t) => {
  const { body } = await mount(t, { supported: false, latest: null });
  assert.match(body.textContent, /Updates from the Console are available on Linux x64 hosts\./);
  assert.equal(body.all("a")[0].getAttribute("href"), "https://github.com/waigoma/kotoyose/releases");
  assert.equal(body.all("button").length, 0);
});
