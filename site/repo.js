// The small Git model behind the page. Commits are only ever added; undo restores the refs.
const people = ["Maya Chen", "Deniz Kaya", "Owen Reed", "Sofia Vega"];

export class Repo {
  commits = new Map();
  remote = {};
  undone = [];
  done = [];
  clock = 0;

  constructor() {
    const c = (msg, by, parents, key) => this.add(msg, people[by], parents, key);
    const start = c("Start Atlas API", 0, []);
    const lookup = c("Add place lookup", 0, [start]);
    const tiles = c("Load map tiles", 3, [lookup]);
    const cache = c("Cache lookup results", 1, [lookup]);
    const merged = c("Merge feature/tiles into main", 0, [cache, tiles]);
    const cancel = c("Cancel slow requests", 2, [merged], "theirs");
    const s1 = c("Search by country", 1, [merged]);
    const s2 = c("wip", 1, [s1]);
    const limit = c("Set request limits", 0, [merged], "ours");
    const s3 = c("Fix typo", 1, [s2]);
    const retry = c("Retry once on timeout", 2, [cancel]);
    const near = c("Find nearby places", 3, [limit]);
    const s4 = c("Add country tests", 1, [s3]);
    const docs = c("Document the API", 0, [limit]);
    const sort = c("Sort nearby by distance", 3, [near]);
    const ttl = c("Keep cache for 300 s", 1, [docs]);
    const slow = c("Log slow requests", 1, [ttl]);
    this.remote = { main: slow, "feature/nearby": near, "fix/timeouts": retry };
    this.s = {
      local: { main: docs, "feature/nearby": sort, "feature/search": s4, "fix/timeouts": retry },
      head: "main", wip: { unstaged: [1, 2, 4, 5], staged: [] }, stash: [], pending: null,
    };
  }

  add(msg, by, parents, key) {
    const n = ++this.clock;
    const id = (Math.imul(n, 2654435761) >>> 0).toString(16).padStart(8, "0").slice(0, 7);
    this.commits.set(id, { id, msg, by, parents, key, t: n });
    return id;
  }

  // Runs one undoable operation. An operation that returns an error leaves the refs alone.
  run(op) {
    const before = structuredClone(this.s);
    const result = op() ?? {};
    if (result.error) this.s = before;
    else if (JSON.stringify(before) !== JSON.stringify(this.s)) { this.done.push(before); this.undone = []; }
    return result;
  }
  step(from, to) {
    if (!from.length) return false;
    to.push(this.s);
    this.s = from.pop();
    return true;
  }
  undo() { return this.step(this.done, this.undone); }
  redo() { return this.step(this.undone, this.done); }

  reach(id) {
    const seen = new Set(), todo = [id];
    while (todo.length) {
      const at = todo.pop();
      if (!at || seen.has(at)) continue;
      seen.add(at);
      todo.push(...this.commits.get(at).parents);
    }
    return seen;
  }
  // Commits on `tip` that `base` lacks, oldest first, without merges.
  only(tip, base) {
    const had = this.reach(base);
    return [...this.reach(tip)].filter(id => !had.has(id)).map(id => this.commits.get(id))
      .filter(c => c.parents.length < 2).sort((a, b) => a.t - b.t);
  }
  log() {
    const seen = new Set();
    for (const id of [...Object.values(this.s.local), ...Object.values(this.remote)]) this.reach(id).forEach(x => seen.add(x));
    return [...seen].map(id => this.commits.get(id)).sort((a, b) => b.t - a.t);
  }
  counts(name) {
    const there = this.remote[name], here = this.s.local[name];
    if (!there || !here) return null;
    const a = this.reach(here), b = this.reach(there);
    return { ahead: [...a].filter(x => !b.has(x)).length, behind: [...b].filter(x => !a.has(x)).length };
  }
  // main and fix/timeouts changed the same lines, so whichever joins second has to be resolved.
  clash(one, two) {
    const keys = id => new Set([...this.reach(id)].map(x => this.commits.get(x).key).filter(Boolean));
    const a = keys(one), b = keys(two);
    return a.size === 1 && b.size === 1 && [...a][0] !== [...b][0];
  }

  merge(from, into, by, resolved) {
    return this.run(() => {
      const a = this.s.local[into], b = this.s.local[from];
      if (this.reach(a).has(b)) return { error: "current" };
      this.s.head = into;
      if (this.reach(b).has(a)) { this.s.local[into] = b; return { fast: true }; }
      if (!resolved && this.clash(a, b)) { this.s.pending = { op: "merge", from, into }; return { conflict: true }; }
      this.s.pending = null;
      this.s.local[into] = this.add(`Merge ${from} into ${into}`, by, [a, b]);
    });
  }

  // `plan` lists { id, action, msg } oldest first; without one every commit is picked.
  rebase(branch, onto, plan, resolved) {
    return this.run(() => {
      const base = this.s.local[onto] ?? this.remote[onto.replace("origin/", "")], tip = this.s.local[branch];
      if (this.reach(base).has(tip)) return { error: "current" };
      if (!plan && this.reach(tip).has(base)) return { error: "current" };
      plan ??= this.only(tip, base).map(c => ({ id: c.id, action: "pick", msg: c.msg }));
      if (!valid(plan)) return { error: "plan" };
      this.s.head = branch;
      if (!resolved && this.clash(base, tip)) { this.s.pending = { op: "rebase", from: branch, into: onto, plan }; return { conflict: true }; }
      this.s.pending = null;
      let at = base;
      for (const c of fold(plan)) {
        const old = this.commits.get(c.id);
        at = this.add(c.msg, old.by, [at], c.key ?? c.ids.map(i => this.commits.get(i).key).find(Boolean));
      }
      this.s.local[branch] = at;
      return { from: plan.length, to: fold(plan).length };
    });
  }

  resolve(by, p = this.s.pending) {
    return p.op === "merge" ? this.merge(p.from, p.into, by, true) : this.rebase(p.from, p.into, p.plan, true);
  }

  move(lines, from, to) {
    return this.run(() => {
      const w = this.s.wip;
      w[from] = w[from].filter(x => !lines.includes(x));
      w[to] = [...w[to], ...lines].sort((a, b) => a - b);
    });
  }
  commit(msg, by) {
    return this.run(() => {
      const w = this.s.wip;
      if (!w?.staged.length) return { error: "nothing" };
      this.s.local[this.s.head] = this.add(msg, by, [this.s.local[this.s.head]]);
      this.s.wip = w.unstaged.length ? { unstaged: w.unstaged, staged: [] } : null;
    });
  }
  stash() {
    return this.run(() => {
      if (!this.s.wip) return { error: "clean" };
      this.s.stash.push(this.s.wip);
      this.s.wip = null;
    });
  }
  pop() {
    return this.run(() => {
      if (!this.s.stash.length) return { error: "empty" };
      if (this.s.wip) return { error: "dirty" };
      this.s.wip = this.s.stash.pop();
    });
  }

  pull() {
    const name = this.s.head, there = this.remote[name], n = this.counts(name);
    if (!there) return { error: "remote" };
    if (!n.behind) return { error: "current" };
    if (n.ahead) return this.rebase(name, "origin/" + name, null, true);
    this.run(() => { this.s.local[name] = there; });
    return { got: n.behind };
  }
  push() {
    const name = this.s.head, n = this.counts(name);
    if (n?.behind) return { error: "rejected" };
    if (n && !n.ahead && !n.behind) return { error: "current" };
    this.remote[name] = this.s.local[name];
    return {};
  }
}

const joins = a => a === "squash" || a === "fixup";
export const valid = plan => {
  const kept = plan.filter(p => p.action !== "drop");
  return kept.length > 0 && !joins(kept[0].action);
};
// The commits a rebase plan leaves behind.
export function fold(plan) {
  const out = [];
  for (const p of plan) {
    if (p.action === "drop") continue;
    if (joins(p.action) && out.length) out.at(-1).ids.push(p.id);
    else out.push({ id: p.id, msg: p.msg, ids: [p.id] });
  }
  return out;
}

// Same lane rules as `independent_layout` in crates/graph/src/lib.rs.
export function layout(commits) {
  const lanes = [];
  let ended = [];
  const free = () => {
    let i = 0;
    while (lanes[i] || ended.includes(i)) i++;
    return i;
  };
  return commits.map(({ id, parents }) => {
    const incoming = [], pass = [];
    lanes.forEach((l, i) => { if (l === id) incoming.push(i); else if (l) pass.push(i); });
    incoming.forEach(i => { lanes[i] = null; });
    const col = incoming[0] ?? free();
    const outgoing = parents.map((p, i) => {
      const k = i ? free() : col;
      lanes[k] = p;
      return k;
    });
    ended = incoming.filter(i => !lanes[i]);
    return { col, pass, incoming, outgoing };
  });
}
