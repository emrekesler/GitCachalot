// node --test site/repo.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { Repo, layout, fold, valid } from "./repo.js";

const tip = (r, b = r.s.head) => r.commits.get(r.s.local[b]);

test("merge adds a two-parent commit, undo and redo move the refs", () => {
  const r = new Repo(), before = r.s.local.main;
  r.merge("feature/nearby", "main", "You");
  assert.deepEqual(tip(r).parents, [before, r.s.local["feature/nearby"]]);
  const after = r.s.local.main;
  assert.ok(r.undo()); assert.equal(r.s.local.main, before);
  assert.ok(r.redo()); assert.equal(r.s.local.main, after);
  assert.equal(r.merge("feature/nearby", "main", "You").error, "current");
});

test("the overlapping branch stops for a conflict, once", () => {
  const r = new Repo(), before = r.s.local.main;
  assert.ok(r.merge("fix/timeouts", "main", "You").conflict);
  assert.equal(r.s.local.main, before);
  r.resolve("You");
  assert.equal(r.s.pending, null);
  assert.equal(tip(r).parents.length, 2);
  assert.ok(!r.merge("main", "feature/nearby", "You").conflict);
  const q = new Repo();
  assert.ok(q.rebase("fix/timeouts", "main").conflict);
  q.resolve("You");
  assert.ok(q.reach(q.s.local["fix/timeouts"]).has(q.s.local.main));
  assert.ok(!q.merge("fix/timeouts", "main", "You").conflict);
});

test("interactive rebase squashes, drops and rejects bad plans", () => {
  const r = new Repo();
  const plan = r.only(r.s.local["feature/search"], r.s.local.main).map(c => ({ id: c.id, action: "pick", msg: c.msg }));
  assert.equal(plan.length, 4);
  plan[1].action = "squash"; plan[2].action = "drop";
  assert.deepEqual(fold(plan).map(c => c.msg), ["Search by country", "Add country tests"]);
  assert.deepEqual(r.rebase("feature/search", "main", plan), { from: 4, to: 2 });
  assert.equal(r.only(r.s.local["feature/search"], r.s.local.main).length, 2);
  plan[0].action = "fixup"; assert.ok(!valid(plan));
  assert.ok(!valid(plan.map(p => ({ ...p, action: "drop" }))));
});

test("pull fast-forwards or rebases; push rejects a rewritten branch", () => {
  const r = new Repo();
  assert.equal(r.push().error, "rejected");
  assert.equal(r.pull().got, 2);
  assert.deepEqual(r.counts("main"), { ahead: 0, behind: 0 });
  r.undo();
  r.merge("feature/search", "main", "You");
  r.pull();
  assert.equal(r.counts("main").behind, 0);
  r.rebase("feature/nearby", "main");
  assert.equal(r.push().error, "rejected");
});

test("partial commits and stash", () => {
  const r = new Repo();
  assert.equal(r.commit("x", "You").error, "nothing");
  r.move([1, 2, 5], "unstaged", "staged");
  r.commit("Widen", "You");
  assert.deepEqual(r.s.wip, { unstaged: [4], staged: [] });
  r.stash(); assert.equal(r.s.wip, null);
  r.pop(); assert.equal(r.s.wip.unstaged.length, 1);
});

test("every lane that leaves a row enters the next one", () => {
  const r = new Repo();
  r.merge("feature/nearby", "main", "You"); r.merge("feature/search", "main", "You"); r.pull();
  const rows = layout(r.log());
  for (let i = 1; i < rows.length; i++) {
    const out = [...new Set([...rows[i - 1].pass, ...rows[i - 1].outgoing])].sort();
    assert.deepEqual([...rows[i].pass, ...rows[i].incoming].sort(), out);
  }
});
