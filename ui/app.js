// The window. Everything it shows comes from `Reader` in src/reader.rs.

const tauri = window.__TAURI__?.core;
/** `butviewAsk` stands in for the app when the page is opened in a browser. */
const ask = (request) => (tauri ? tauri.invoke('ask', { request }) : window.butviewAsk(request));

const CONTEXT = [0, 1, 3, 6, 12, 25, 60, 100000];
/** Longer lists of files are grouped by folder. */
const FLAT = 20;
const LINE = 22;
const NARROW = 760;

const $ = (id) => document.getElementById(id);
const scroller = $('diff');
const page = $('page');

const kept = (name, fallback) => localStorage.getItem(name) ?? fallback;
const state = {
  repository: null,
  projects: [],
  workspace: null,
  /** The diff on screen, and the key of the row it belongs to. */
  diff: null,
  key: null,
  view: kept('view', 'unified'),
  /** What an open branch lists: its changed files, or its commits. */
  list: kept('list', 'files'),
  theme: kept('theme', matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'),
  context: 2,
  ignoreWhitespace: false,
  filter: '',
  empties: false,
  /** The pull request of each branch, and when they were asked for. */
  pulls: {},
  pulled: 0,
  /** The workspace list as it is drawn. */
  items: [],
  /** Branches opened or closed, by key, and which of those were by hand. */
  open: new Map(),
  byHand: new Map(),
  reading: null,
};

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) {
      continue;
    }
    if (name === 'class') {
      node.className = value;
    } else if (name.startsWith('on')) {
      node.addEventListener(name.slice(2), value);
    } else {
      node.setAttribute(name, value === true ? '' : value);
    }
  }
  node.append(...children.flat().filter((child) => child !== null && child !== undefined));
  return node;
}

function icon(name, size, path, props = '') {
  const holder = el('span');
  holder.innerHTML = `<svg class="${name}" ${props || 'aria-hidden="true"'} width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">${path}</svg>`;
  return holder.firstChild;
}

const chevron = () => icon('chevron', 12, '<path d="m4.5 3 3 3-3 3"/>');
const ring = (label) => icon('ring', 12, '<circle cx="6" cy="6" r="4.5"/>', label ? `role="img" aria-label="${label}"` : '');

function counts(added, removed) {
  return el('span', { class: 'counts' },
    added ? el('span', { class: 'plus' }, `+${added}`) : null,
    removed ? el('span', { class: 'minus' }, `−${removed}`) : null);
}

let noticeTimer = 0;
function notice(text) {
  clearTimeout(noticeTimer);
  $('notice').textContent = text;
  noticeTimer = setTimeout(() => { $('notice').textContent = ''; }, 6000);
}

const narrow = () => innerWidth <= NARROW;

// Repositories

/** The answer to anything that changes the list of projects. */
function known(answer) {
  state.repository = answer.repository;
  state.projects = answer.projects;
  $('repository').firstElementChild.textContent = answer.repository?.name ?? 'Open a project';
  $('star').hidden = !answer.repository;
  if (answer.repository) {
    drawStar($('star'), answer.repository);
  }
  drawProjects();
}

async function start(answer) {
  state.workspace = null;
  state.diff = null;
  state.key = null;
  state.items = [];
  state.pulls = {};
  state.pulled = 0;
  known(answer);
  recall();
  if (answer.repository) {
    // A repository with many worktrees takes a moment.
    $('list').replaceChildren();
    page.replaceChildren(el('p', { class: 'empty' }, `Reading ${answer.repository.name}…`));
    await refresh();
    pull();
    return;
  }
  $('base').textContent = '';
  $('list').replaceChildren();
  page.replaceChildren(el('div', { class: 'intro' }, el('div', {},
    el('h1', {}, 'Open a project'),
    el('p', {}, 'Pick a folder with a git repository in it. You see its worktrees and commits, and with GitButler every applied branch.'),
    el('p', {}, el('button', { class: 'action', onclick: pick }, 'Open folder…')))));
}

function drawStar(button, project) {
  button.setAttribute('aria-pressed', String(project.favorite));
  button.setAttribute('aria-label', `Favorite ${project.name}`);
  button.title = project.favorite ? 'Remove from favorites' : 'Add to favorites';
  button.innerHTML = '<svg aria-hidden="true" width="16" height="16" viewBox="0 0 16 16"><path d="m8 1.8 1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z"/></svg>';
}

function ago(seconds) {
  const passed = Date.now() / 1000 - seconds;
  const format = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
  for (const [unit, size] of [['year', 31536000], ['month', 2592000], ['week', 604800], ['day', 86400], ['hour', 3600], ['minute', 60]]) {
    if (passed >= size) {
      return format.format(-Math.floor(passed / size), unit);
    }
  }
  return 'just now';
}

function drawProjects() {
  const words = $('find').value.toLowerCase().split(/\s+/).filter(Boolean);
  const found = (state.projects ?? []).filter((project) => words.every((word) => project.short.toLowerCase().includes(word)));
  const byName = (a, b) => a.name.localeCompare(b.name);
  const section = (title, projects) => (projects.length ? [el('h2', {}, title), ...projects.map(drawProject)] : []);
  $('find').hidden = (state.projects ?? []).length < 6;
  $('known').replaceChildren(
    ...section('Favorites', found.filter((p) => p.favorite).sort(byName)),
    ...section('History', found.filter((p) => !p.favorite)),
    found.length || !words.length ? '' : el('p', { class: 'muted' }, 'No project matches'));
}

function drawProject(project) {
  const star = el('button', { class: 'icon star', onclick: () => favorite(project) });
  drawStar(star, project);
  const current = project.path === state.repository?.path;
  return el('div', { class: 'project' },
    el('button', { class: 'go', title: project.path, 'aria-current': current ? 'true' : null, onclick: () => open(project.path) },
      el('strong', {}, project.name), el('span', { class: 'cut muted' }, project.short), el('span', { class: 'muted' }, ago(project.opened))),
    star,
    el('button', { class: 'icon', title: 'Remove from this list', 'aria-label': `Remove ${project.name} from this list`, onclick: () => forget(project) }, '×'));
}

async function favorite(project) {
  try {
    known(await ask({ ask: 'favorite', path: project.path, favorite: !project.favorite }));
  } catch (error) {
    notice(String(error));
  }
}

async function forget(project) {
  try {
    known(await ask({ ask: 'forget', path: project.path }));
  } catch (error) {
    notice(String(error));
  }
}

async function open(path) {
  $('projects').hidePopover();
  scroller.focus();
  if (path === state.repository?.path) {
    return;
  }
  try {
    // After what is being read now, so its answer is not shown as this one's.
    const answer = await inTurnAnswer(() => ask({ ask: 'open', path }));
    await start(answer);
  } catch (error) {
    notice(String(error));
  }
}

async function pick() {
  $('projects').hidePopover();
  const path = await tauri?.invoke('pick');
  if (path) {
    await open(path);
  }
}

// Reading

/** Only one read at a time: a later one waits for the one before. */
let queue = Promise.resolve();
function inTurn(work) {
  queue = queue.then(work).catch((error) => notice(String(error)));
  return queue;
}

/** The same, for work whose answer or error is wanted. */
function inTurnAnswer(work) {
  const answer = queue.then(work);
  queue = answer.catch(() => {});
  return answer;
}

function refresh() {
  return inTurn(async () => {
    const workspace = await ask({ ask: 'workspace' });
    state.workspace = workspace;
    state.items = arrange(workspace.rows);
    if (workspace.warning) {
      notice(workspace.warning);
    }
    $('base').textContent = workspace.base ? `compared with ${workspace.base}` : '';
    await load(workspace.selected);
  });
}

/** Asked for after the rest, since GitHub takes a moment and may not answer. */
async function pull() {
  const path = state.repository?.path;
  // GitButler says so itself.
  if (!path || !state.workspace || state.workspace.gitbutler || Date.now() - state.pulled < 60000) {
    return;
  }
  state.pulled = Date.now();
  const pulls = await ask({ ask: 'pulls' }).catch(() => null);
  if (!pulls || path !== state.repository?.path) {
    return;
  }
  state.pulls = pulls;
  drawList();
  if (state.diff) {
    drawTotals();
  }
}

function pullOf(branch, words = false) {
  const found = state.pulls[branch];
  if (!found) {
    return null;
  }
  const label = `Pull request ${found.number}, ${found.state}`;
  return el('span', { class: `pull ${found.state}`, title: label, 'aria-label': label }, `#${found.number}${words ? ` ${found.state}` : ''}`);
}

let wanted = null;
function select(key) {
  wanted = key;
  state.key = key;
  reveal(key);
  drawList();
  if (narrow()) {
    showList(false);
  }
  return inTurn(async () => {
    // Clicking quickly through the list only reads where it stops.
    if (wanted === key) {
      await load(key);
    }
  });
}

async function load(key) {
  if (!key) {
    state.diff = null;
    state.key = null;
    drawList();
    page.replaceChildren(el('p', { class: 'empty' }, 'There is nothing to read in this repository yet.'));
    return;
  }
  const diff = await ask({ ask: 'diff', key, context: CONTEXT[state.context], ignoreWhitespace: state.ignoreWhitespace });
  const before = state.diff;
  diff.source = JSON.stringify({ ...diff, load: 0 });
  // A refresh that finds nothing new leaves the page alone.
  if (before && before.source === diff.source) {
    before.load = diff.load;
    drawList();
    return;
  }
  const place = before && (before.key === diff.key || before.title === diff.title) ? where() : null;
  const folds = place ? new Map(before.files.map((f) => [f.path, f])) : new Map();
  for (const file of diff.files) {
    const old = folds.get(file.path);
    // What was opened or closed by hand stays so, unless the file is new again.
    file.open = old && old.viewed === file.viewed ? old.open : !file.viewed && !file.folded;
  }
  state.diff = diff;
  state.key = diff.key;
  if (before?.key !== diff.key) {
    reveal(diff.key);
  }
  state.reading = null;
  drawPage();
  if (place) {
    goBack(place);
  } else {
    scroller.scrollTop = 0;
  }
  follow();
  drawList();
}

// The workspace list

const shown = (file) => {
  const path = file.path.toLowerCase();
  // Each word is part of the path, or the letters of the name in order.
  return state.filter.toLowerCase().split(/\s+/).filter(Boolean).every((word) => {
    let at = 0;
    for (const letter of file.name.toLowerCase()) {
      at += letter === word[at] ? 1 : 0;
    }
    return path.includes(word) || at === word.length;
  });
};

/** Puts the rows of each branch together. */
function arrange(rows) {
  const items = [];
  let worktree = false;
  let tree = null;
  let empties = null;
  let apart = false;
  for (const row of rows) {
    if (row.icon === 'gap') {
      tree = null;
      apart = true;
      continue;
    }
    if (row.icon === 'heading') {
      worktree = row.title === 'Worktrees';
      items.push({ heading: row.title, worktree });
    } else if (row.icon === 'empties') {
      empties = { empties: row, rows: [] };
      items.push(empties);
    } else if (row.icon === 'empty') {
      empties.rows.push(row);
    } else if (row.icon === 'note') {
      const place = row.title.match(/^in (.+)$/)?.[1];
      const older = row.title.match(/^and (\d+) older$/)?.[1];
      if (tree && !tree.title && place) {
        tree.title = place;
      } else {
        tree?.notes.push(row.title);
        tree.more += Number(older ?? 0);
      }
    } else if (row.icon === 'branch' || (row.lane !== null && !tree)) {
      const branch = row.icon === 'branch' ? row : null;
      tree = { key: `tree:${row.key}`, branch, title: branch?.title, worktree, apart: apart && !worktree, rows: branch ? [] : [row], notes: [], more: 0 };
      items.push(tree);
    } else if (tree) {
      tree.rows.push(row);
    } else {
      items.push({ row });
    }
    apart = false;
  }
  return items;
}

const trees = () => state.items.filter((item) => item.rows && item.key);
const holds = (tree, key) => tree.branch?.key === key || tree.rows.some((row) => row.key === key);
const byCommit = (tree) => tree.rows.filter((row) => row.icon !== 'uncommitted');
/** A commit can only be on screen among the others. */
const listOf = (tree) => (byCommit(tree).some((row) => row.key === state.key) ? 'commits' : state.list);
function isOpen(tree) {
  if (listOf(tree) === 'files') {
    // Only the files of what is being read are known.
    return holds(tree, state.key) && state.open.get(tree.key) !== false;
  }
  // A repository can have a lot of worktrees, and only a few applied branches.
  return state.open.get(tree.key) ?? !tree.worktree;
}

/** What was opened and closed by hand is remembered for each project. */
function recall() {
  try {
    state.byHand = new Map(Object.entries(JSON.parse(kept(`open:${state.repository?.path}`, '{}'))));
  } catch {
    state.byHand = new Map();
  }
  state.open = new Map(state.byHand);
}

function reveal(key) {
  const tree = trees().find((each) => holds(each, key));
  if (tree) {
    state.open.set(tree.key, true);
  }
}

function setOpen(some, open) {
  for (const tree of some) {
    state.open.set(tree.key, open);
    state.byHand.set(tree.key, open);
  }
  // Branches that are gone are forgotten here.
  const known = trees().filter((tree) => state.byHand.has(tree.key)).map((tree) => [tree.key, state.byHand.get(tree.key)]);
  localStorage.setItem(`open:${state.repository.path}`, JSON.stringify(Object.fromEntries(known)));
  drawList();
}

function drawChoice() {
  for (const button of $('choice').children) {
    button.setAttribute('aria-pressed', String(button.dataset.list === state.list));
  }
}

function setList(list) {
  state.list = list;
  localStorage.setItem('list', list);
  drawChoice();
  const tree = trees().find((each) => holds(each, state.key));
  if (list === 'files' && tree?.branch?.readable && tree.branch.key !== state.key) {
    select(tree.branch.key);
    return;
  }
  if (tree) {
    state.open.set(tree.key, true);
  }
  drawList();
}

function drawList() {
  const list = $('list');
  const top = list.scrollTop;
  const focused = document.activeElement?.dataset?.focus;
  list.replaceChildren(...state.items.flatMap(drawItem));
  list.scrollTop = top;
  if (focused) {
    [...list.querySelectorAll('[data-focus]')].find((node) => node.dataset.focus === focused)?.focus({ preventScroll: true });
  }
}

function drawItem(item) {
  if (item.heading) {
    const all = item.worktree && state.list === 'commits' ? trees().filter((tree) => tree.worktree) : [];
    const open = all.every(isOpen);
    // The one being read stays open.
    const change = open ? all.filter((tree) => !holds(tree, state.key)) : all;
    return el('div', { class: 'heading' }, el('h2', {}, item.heading),
      all.length ? el('button', { 'data-focus': 'all', onclick: () => setOpen(change, !open) }, open ? 'Collapse all' : 'Expand all') : null);
  }
  if (item.empties) {
    return el('div', { class: `tree${state.empties ? ' open' : ''}` },
      el('button', { class: 'row muted empties', 'aria-expanded': String(state.empties), 'data-focus': 'empties', title: item.empties.detail, onclick: () => { state.empties = !state.empties; drawList(); } },
        chevron(), el('span', { class: 'cut' }, item.empties.title)),
      state.empties ? item.rows.map((row) => el('div', { class: 'aside', title: row.detail }, el('span', { class: 'cut' }, row.title), pullOf(row.detail, true))) : null);
  }
  return item.row ? drawRow(item.row) : drawTree(item);
}

function drawTree(tree) {
  const { branch } = tree;
  const open = isOpen(tree);
  const current = Boolean(branch) && branch.key === state.key;
  const active = holds(tree, state.key);
  const list = listOf(tree);
  const read = () => select(branch?.readable ? branch.key : tree.rows[0].key);
  const toggle = () => {
    if (list === 'files' && !active) {
      read();
    } else {
      setOpen([tree], !open);
    }
  };
  const at = tree.title.lastIndexOf('/') + 1;
  const commits = byCommit(tree).length + tree.more;
  const changes = tree.rows.find((row) => row.icon === 'uncommitted')?.detail;
  const checks = { failing: 'checks failing', pending: 'checks running', passing: '✓' }[branch?.checks];
  // The name opens the diff of the whole branch, and closes it again.
  const press = () => {
    if (branch?.readable ? current && open : active || list === 'commits') {
      toggle();
    } else {
      read();
    }
  };
  const name = el('button', { class: 'row branch', title: tree.title, 'data-focus': tree.key, 'aria-current': current ? 'true' : null, onclick: press },
    el('span', { class: 'cut' }, at ? el('span', { class: 'prefix' }, tree.title.slice(0, at)) : null, tree.title.slice(at)),
    // What is closed should not hide that there is work to commit.
    !open && changes ? el('span', { title: `${changes} uncommitted` }, ring(`${changes} uncommitted`)) : null,
    pullOf(tree.title),
    branch?.detail ? el('span', { class: 'detail' }, branch.detail) : null,
    checks ? el('span', { class: `detail ${branch.checks}`, 'aria-label': branch.checks === 'passing' ? 'checks passed' : null }, checks) : null,
    commits ? el('span', { class: 'detail', 'aria-label': commits === 1 ? '1 commit' : `${commits} commits` }, String(commits)) : null);
  return el('div', { class: `tree${open ? ' open' : ''}${active ? ' active' : ''}${tree.apart ? ' stack' : ''}` },
    el('div', { class: `head${current ? ' on' : active && !open ? ' inside' : ''}` },
      el('button', { class: 'fold', 'aria-expanded': String(open), 'aria-label': `Commits of ${tree.title}`, 'data-focus': `fold:${tree.key}`, onclick: toggle }, chevron()), name),
    open ? drawInside(tree, list, current) : null);
}

function drawInside(tree, list, current) {
  const rows = list === 'commits' ? tree.rows : tree.rows.filter((row) => row.icon === 'uncommitted');
  return [
    ...rows.flatMap(drawRow),
    ...(list === 'commits' ? tree.notes.map((note) => el('div', { class: 'aside' }, note)) : []),
    ...(list === 'files' && current ? drawFiles() : []),
  ];
}

function drawRow(row) {
  const current = row.key === state.key;
  const commit = row.icon === 'commit' || row.icon === 'conflict';
  const button = el('button', { class: `row ${row.icon}${commit ? ' commit' : ''}`, title: row.title, 'data-focus': row.key, 'aria-current': current ? 'true' : null, onclick: () => select(row.key) },
    row.icon === 'uncommitted' ? ring() : null,
    el('span', { class: commit ? 'text' : 'cut' }, row.title),
    row.detail ? el('span', { class: 'detail' }, row.detail) : null);
  return current ? [button, ...drawFiles()] : [button];
}

function drawFiles() {
  // Until the new diff is read, the files still belong to the last one.
  if (state.diff?.key !== state.key) {
    return [];
  }
  const files = state.diff.files.filter(shown);
  if (!files.length && state.filter) {
    return [el('div', { class: 'folder' }, 'No file matches')];
  }
  const grouped = files.length > FLAT && !state.filter;
  const names = new Map();
  for (const file of files) {
    names.set(file.name, (names.get(file.name) ?? 0) + 1);
  }
  const out = [];
  let dir = null;
  for (const file of files) {
    if (grouped && file.dir !== dir) {
      dir = file.dir;
      out.push(el('div', { class: 'folder', title: dir }, dir || 'Top folder'));
    }
    const twin = !grouped && names.get(file.name) > 1 && file.dir;
    out.push(el('button', { class: `row file${file.viewed ? ' seen' : ''}${file === state.reading ? ' reading' : ''}`, title: file.path, 'data-focus': `file:${file.path}`, onclick: () => { if (narrow()) { showList(false); } goTo(file); } },
      el('span', { class: `mark ${file.status}`, title: file.status, 'aria-label': file.status }, file.status[0].toUpperCase()),
      el('span', { class: 'cut' }, file.name),
      twin ? el('span', { class: 'detail' }, file.dir) : null,
      file.viewed ? icon('check', 14, '<path d="m3 7.5 2.7 2.7L11 4.5"/>', 'role="img" aria-label="viewed"') : null,
      counts(file.added, file.removed)));
  }
  return out;
}

// The diff

function drawPage() {
  const { diff } = state;
  const { paragraphs, trailers } = diff.message;
  watcher.disconnect();
  page.replaceChildren(
    el('div', { class: 'intro' },
      el('div', { class: 'top' },
        el('div', {}, el('h1', {}, diff.title), el('div', { class: 'meta' })),
        el('div', { class: 'progress' })),
      paragraphs.map((text) => el('p', {}, text)),
      trailers.length ? el('p', { class: 'quiet' }, trailers.join('\n')) : null),
    ...diff.files.map(drawFile),
    el('p', { class: 'empty', id: 'nothing' }));
  drawTotals();
  applyFilter();
}

function drawTotals() {
  const { files, about } = state.diff;
  const sum = (name) => files.reduce((total, file) => total + file[name], 0);
  const seen = files.filter((file) => file.viewed).length;
  const facts = (about ?? '').split(' · ').filter(Boolean);
  // Where a commit is comes before who made it and when.
  const lane = facts.at(-1)?.startsWith('in ') ? facts.pop().slice(3) : facts.shift();
  page.querySelector('.meta').replaceChildren(...[
    lane ? el('span', {}, lane) : null,
    pullOf(trees().find((tree) => holds(tree, state.key))?.title, true),
    files.length ? el('span', {}, files.length === 1 ? '1 file' : `${files.length} files`) : null,
    files.length ? counts(sum('added'), sum('removed')) : null,
    ...facts.map((fact) => el('span', {}, fact)),
  ].filter(Boolean));
  page.querySelector('.progress').replaceChildren(...(files.length ? [
    el('span', {}, `${seen} of ${files.length} viewed`),
    el('i', { 'aria-hidden': 'true' }, el('b', { style: `width: ${(seen / files.length) * 100}%` })),
  ] : []));
}

function applyFilter() {
  const { files } = state.diff;
  for (const file of files) {
    file.node.hidden = !shown(file);
  }
  const none = files.every((file) => file.node.hidden);
  $('nothing').textContent = !files.length ? 'No changes.' : none ? 'No file here matches the filter.' : '';
}

function drawFile(file) {
  file.body = el('div', { class: 'body' });
  file.box = el('input', { type: 'checkbox', onchange: () => mark(file, file.box.checked) });
  file.button = el('button', { class: 'open', onclick: () => fold(file, !file.open) },
    chevron(),
    el('span', { class: 'name' }, file.name),
    el('span', { class: 'cut muted' }, file.oldPath ? `from ${file.oldPath}` : file.dir));
  const word = { added: 'New file', deleted: 'Deleted', renamed: 'Renamed' }[file.status];
  file.node = el('section', { class: 'change', 'aria-label': file.path },
    el('header', {}, file.button, el('span', { class: 'kind' }, word ?? null, counts(file.added, file.removed)),
      el('label', {}, file.box, 'Viewed')),
    file.body);
  file.node.file = file;
  drawFold(file);
  return file.node;
}

/** Shows a file open or closed. Its lines are only drawn once they are near. */
function drawFold(file) {
  file.box.checked = file.viewed;
  file.button.setAttribute('aria-expanded', String(file.open));
  file.node.classList.toggle('closed', !file.open);
  file.node.classList.toggle('seen', file.viewed);
  file.node.classList.toggle('shows', file.open || Boolean(!file.viewed && file.folded));
  file.drawn = false;
  file.body.style.minHeight = '';
  watcher.unobserve(file.node);
  if (file.open) {
    file.body.hidden = false;
    file.body.replaceChildren();
    file.body.style.minHeight = `${(file.lines + file.hunks.length) * LINE}px`;
    watcher.observe(file.node);
  } else {
    const why = !file.viewed && file.folded;
    file.body.hidden = !why;
    file.body.replaceChildren(why ? el('div', { class: 'note' }, `${file.folded}, folded. `, el('button', { onclick: () => fold(file, true) }, 'Show it')) : '');
  }
}

const watcher = new IntersectionObserver((entries) => {
  for (const entry of entries) {
    if (entry.isIntersecting && entry.target.file) {
      drawBody(entry.target.file);
    }
  }
}, { root: scroller, rootMargin: '1200px 0px' });

/** Changes the page without moving what is being read. */
function steady(node, change) {
  const above = node.getBoundingClientRect().bottom <= scroller.getBoundingClientRect().top + 1;
  const before = node.offsetHeight;
  change();
  if (above) {
    scroller.scrollTop += node.offsetHeight - before;
  }
}

function drawBody(file) {
  if (file.drawn || !file.open) {
    return;
  }
  file.drawn = true;
  watcher.unobserve(file.node);
  steady(file.node, () => {
    file.body.style.minHeight = '';
    drawHunks(file);
  });
  if (!file.colored && file.hunks.length) {
    file.colored = true;
    color(file);
  }
}

async function color(file) {
  const { diff } = state;
  const hunks = await ask({ ask: 'colors', load: diff.load, file: diff.files.indexOf(file) }).catch(() => null);
  if (diff !== state.diff) {
    return;
  }
  if (!hunks) {
    file.colored = false;
    return;
  }
  file.hunks = hunks;
  // Replacing the lines would drop text that is being selected.
  const selection = getSelection();
  if (file.drawn && (selection.isCollapsed || !selection.containsNode(file.body, true))) {
    steady(file.node, () => drawHunks(file));
  }
}

function drawHunks(file) {
  const split = state.view === 'split' && file.added > 0 && file.removed > 0;
  const whole = file.status === 'added' || file.status === 'deleted';
  // Each side scrolls sideways, and is selected, on its own.
  const sides = split ? ['old', 'new'] : [null];
  const panes = sides.map((side, index) => {
    const lines = el('div', { class: 'lines' });
    for (const hunk of file.hunks) {
      const node = el('div', { class: index === 0 ? 'hunk' : null });
      if (hunk.gap > 0 || hunk.section) {
        const skipped = hunk.gap === 1 ? '1 unchanged line' : `${hunk.gap} unchanged lines`;
        node.append(el('div', { class: 'gap' }, index === 0 ? [hunk.gap > 0 ? el('span', {}, skipped) : null, hunk.section ? el('code', {}, hunk.section) : null] : null));
      }
      const drawn = side
        ? hunk.pairs.map((pair) => drawLine(hunk.lines[pair[index]], side))
        : hunk.lines.map((line) => drawLine(line, line.kind === 'del' ? 'old' : 'new'));
      node.append(...drawn);
      lines.append(node);
    }
    return el('div', { class: 'pane' }, lines);
  });
  const scrolled = [...file.body.querySelectorAll('.pane')].map((pane) => pane.scrollLeft);
  file.body.replaceChildren(
    ...file.notes.map((note) => el('div', { class: 'note' }, note)),
    file.hunks.length ? el('div', { class: `sides${split ? ' split' : ''}${whole ? ' whole' : ''}` }, panes) : '');
  // Colors arrive a moment after the text.
  if (scrolled.length === panes.length) {
    panes.forEach((pane, index) => { pane.scrollLeft = scrolled[index]; });
  }
}

function drawLine(line, side) {
  if (!line) {
    return el('div', { class: 'ln none' });
  }
  const code = el('span', { class: 'cd' });
  const indented = line.kind === 'indent';
  const before = indented && side === 'old';
  // The marked part of an indented line is its new indentation.
  const parts = before ? [[line.was, '', false], ...line.parts.filter((part) => !part[2])] : line.parts;
  for (const [text, kind, changed] of parts) {
    const name = `${kind}${changed ? ' word' : ''}`.trim();
    code.append(name ? el('span', { class: name }, text) : text);
  }
  const deeper = indented && line.parts.reduce((length, part) => length + (part[2] ? part[0].length : 0), 0) > line.was.length;
  const signs = { add: '+', del: '−', same: '', indent: before ? '' : deeper ? '→' : '←' };
  return el('div', { class: `ln ${line.kind}`, title: indented ? 'Only the indentation changed' : null },
    el('span', { class: 'no' }, String(line[side] ?? '')),
    el('span', { class: 'sg' }, signs[line.kind]),
    code);
}

// Moving around

const top = (node) => node.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
const visible = () => (state.diff?.files ?? []).filter((file) => !file.node.hidden);

/** The file at the top of the page. */
function current() {
  const files = visible();
  return files.findLast((file) => top(file.node) <= 2) ?? files[0];
}

function follow() {
  const file = current();
  if (file === state.reading) {
    return;
  }
  state.reading = file ?? null;
  for (const node of $('list').querySelectorAll('.file')) {
    const on = node.dataset.focus === `file:${file?.path}`;
    node.classList.toggle('reading', on);
    if (on) {
      node.scrollIntoView({ block: 'nearest' });
    }
  }
}

function goTo(file) {
  drawBody(file);
  // Files above may be drawn by getting here, so this settles in a few steps.
  for (let step = 0; step < 3; step++) {
    scroller.scrollTop += top(file.node);
  }
  follow();
}

function where() {
  const file = current();
  return file && scroller.scrollTop > 0 ? { path: file.path, offset: top(file.node), top: scroller.scrollTop } : null;
}

function goBack(place) {
  const file = state.diff.files.find((f) => f.path === place.path);
  if (!file) {
    scroller.scrollTop = place.top;
    return;
  }
  drawBody(file);
  scroller.scrollTop += top(file.node) - place.offset;
}

function stepFile(by) {
  const files = visible();
  const at = files.indexOf(current());
  // Going back first returns to the top of a file being read.
  const inside = files[at] && top(files[at].node) < -2;
  const before = files[at] && top(files[at].node) > 2;
  const next = files[by > 0 ? (before ? at : at + 1) : inside ? at : at - 1];
  if (next) {
    goTo(next);
  } else if (by < 0) {
    scroller.scrollTop = 0;
  }
}

function stepChange(by) {
  const files = visible().filter((file) => file.open && file.hunks.length);
  const line = 45 + 8;
  const from = files.indexOf(current());
  const order = by > 0 ? files.slice(Math.max(from, 0)) : files.slice(0, from + 1).reverse();
  for (const file of order) {
    drawBody(file);
    const hunks = [...file.body.querySelectorAll('.hunk')];
    const next = by > 0 ? hunks.find((h) => top(h) > line + 2) : hunks.reverse().find((h) => top(h) < line - 2);
    if (next) {
      scroller.scrollTop += top(next) - line;
      follow();
      return;
    }
  }
}

function stepSource(by) {
  // Every row that can be read, with the ones out of sight.
  const rows = state.items.flatMap((item) => (item.row ? [{ row: item.row, seen: true }]
    : item.key ? [{ row: item.branch, seen: true }, ...item.rows.map((row) => ({ row, seen: isOpen(item) && (listOf(item) === 'commits' || row.icon === 'uncommitted') }))] : []))
    .filter(({ row }) => row?.readable);
  const at = rows.findIndex(({ row }) => row.key === state.key);
  const next = by > 0 ? rows.slice(at + 1).find((r) => r.seen) : rows.slice(0, Math.max(at, 0)).findLast((r) => r.seen);
  if (next) {
    select(next.row.key);
    $('list').querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' });
  }
}

// Changing what is shown

function fold(file, open) {
  file.open = open;
  const away = top(file.node) < 0;
  drawFold(file);
  if (open) {
    drawBody(file);
  }
  if (away) {
    goTo(file);
  }
}

async function mark(file, viewed) {
  const { diff } = state;
  try {
    await ask({ ask: 'viewed', load: diff.load, file: diff.files.indexOf(file), viewed });
  } catch (error) {
    file.box.checked = file.viewed;
    notice(String(error));
    return;
  }
  file.viewed = viewed;
  // What is compared on a refresh has to know about the mark too.
  const source = JSON.parse(diff.source);
  source.files[diff.files.indexOf(file)].viewed = viewed;
  diff.source = JSON.stringify(source);
  if (diff !== state.diff) {
    return;
  }
  fold(file, !viewed);
  drawTotals();
  drawList();
}

async function markAndGo() {
  const file = current();
  // While another diff is being read, this is still the one before.
  if (!file || state.diff.key !== state.key) {
    return;
  }
  const viewed = !file.viewed;
  await mark(file, viewed);
  const files = visible();
  const next = files.slice(files.indexOf(file) + 1).find((f) => !f.viewed);
  if (viewed && next) {
    goTo(next);
  }
}

function setView(view) {
  state.view = view;
  localStorage.setItem('view', view);
  for (const button of $('layout').children) {
    button.setAttribute('aria-pressed', String(button.dataset.view === view));
  }
  if (state.diff) {
    const place = where();
    for (const file of state.diff.files.filter((f) => f.drawn)) {
      drawHunks(file);
    }
    if (place) {
      goBack(place);
    }
  }
}

function setTheme(theme) {
  state.theme = theme;
  localStorage.setItem('theme', theme);
  document.documentElement.dataset.theme = theme;
  $('theme').title = theme === 'dark' ? 'Use light colors' : 'Use dark colors';
  $('theme').setAttribute('aria-label', $('theme').title);
}

function setContext(by) {
  const next = Math.min(Math.max(state.context + by, 0), CONTEXT.length - 1);
  if (next !== state.context) {
    state.context = next;
    notice(next === CONTEXT.length - 1 ? 'Whole files' : `${CONTEXT[next]} lines around each change`);
    inTurn(() => load(state.key));
  }
}

function setWhitespace() {
  state.ignoreWhitespace = !state.ignoreWhitespace;
  notice(state.ignoreWhitespace ? 'Whitespace changes hidden' : 'Whitespace changes shown');
  inTurn(() => load(state.key));
}

function foldAll() {
  const files = visible();
  const open = files.every((file) => !file.open);
  const file = current();
  for (const each of files) {
    each.open = open;
    drawFold(each);
  }
  if (file) {
    goTo(file);
  }
}

function showList(show) {
  $('workspace').hidden = !show;
  $('edge').hidden = !show;
  $('panes').classList.toggle('alone', !show);
}

function setWidth(width) {
  const next = Math.round(Math.min(Math.max(width, 240), 640));
  localStorage.setItem('side', next);
  document.documentElement.style.setProperty('--side-width', `${next}px`);
}

// Keys: the same as in the terminal app

const KEYS = [
  [['j', 'ArrowDown'], 'j', 'Scroll down', () => scroller.scrollBy(0, LINE * 3)],
  [['k', 'ArrowUp'], 'k', 'Scroll up', () => scroller.scrollBy(0, -LINE * 3)],
  [[' ', 'PageDown'], 'space', 'Page down', () => scroller.scrollBy(0, scroller.clientHeight - 88)],
  [['PageUp'], 'page up', 'Page up', () => scroller.scrollBy(0, 88 - scroller.clientHeight)],
  [['g', 'Home'], 'g', 'Go to the top', () => { scroller.scrollTop = 0; }],
  [['G', 'End'], 'G', 'Go to the last file', () => { const file = visible().at(-1); if (file) { goTo(file); } }],
  [['J', ']'], 'J', 'Next file', () => stepFile(1)],
  [['K', '['], 'K', 'Previous file', () => stepFile(-1)],
  [['n'], 'n', 'Next change', () => stepChange(1)],
  [['N', 'p'], 'N', 'Previous change', () => stepChange(-1)],
  [[')'], ')', 'Next branch or commit', () => stepSource(1)],
  [['('], '(', 'Previous branch or commit', () => stepSource(-1)],
  [['v'], 'v', 'Mark the file as viewed and go to the next one', markAndGo],
  [['Enter'], 'enter', 'Fold or unfold the file', () => { const file = current(); if (file) { fold(file, !file.open); } }],
  [['z'], 'z', 'Fold or unfold every file', foldAll],
  [['/', 't'], '/', 'Filter files', () => { showList(true); $('filter').focus(); $('filter').select(); }],
  [['c'], 'c', 'List the files or the commits of a branch', () => setList(state.list === 'files' ? 'commits' : 'files')],
  [['s'], 's', 'Side by side or unified', () => setView(state.view === 'split' ? 'unified' : 'split')],
  [['+', '='], '+', 'More lines around changes', () => setContext(1)],
  [['-'], '-', 'Fewer lines around changes', () => setContext(-1)],
  [['w'], 'w', 'Hide or show whitespace changes', setWhitespace],
  [['o'], 'o', 'Switch project', () => $('projects').togglePopover()],
  [['b'], 'b', 'Hide or show the workspace', () => showList($('workspace').hidden)],
  [['>'], '>', 'Wider workspace', () => setWidth($('workspace').offsetWidth + 24)],
  [['<'], '<', 'Narrower workspace', () => setWidth($('workspace').offsetWidth - 24)],
  [['r'], 'r', 'Read everything again', () => { notice('Refreshed'); state.pulled = 0; refresh().then(pull); }],
  [['?'], '?', 'Show or hide this help', help],
];

function help() {
  const dialog = $('help');
  if (dialog.open) {
    dialog.close();
  } else {
    dialog.showModal();
  }
}

addEventListener('keydown', (event) => {
  if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) {
    return;
  }
  const { target } = event;
  if (target === $('filter')) {
    if (event.key === 'Escape') {
      $('filter').value = '';
      filter();
    }
    if (event.key === 'Escape' || event.key === 'Enter') {
      event.preventDefault();
      scroller.focus();
    }
    return;
  }
  if ($('projects').matches(':popover-open')) {
    // Escape closes it by itself.
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const rows = [...$('projects').querySelectorAll('.go, #pick')];
      const at = rows.indexOf(document.activeElement) + (event.key === 'ArrowDown' ? 1 : -1);
      rows[Math.min(Math.max(at, 0), rows.length - 1)].focus();
    } else if (event.key === 'Enter' && target === $('find')) {
      // Closing gives the focus back, and the button that gets it would be pressed.
      event.preventDefault();
      $('projects').querySelector('.go')?.click();
    } else if (event.key === 'o' && target !== $('find')) {
      $('projects').hidePopover();
    }
    return;
  }
  if ($('help').open && event.key !== '?') {
    return;
  }
  // Enter and space press a button that has the focus.
  if ((event.key === 'Enter' || event.key === ' ') && target.closest('button, input')) {
    return;
  }
  if (event.key === 'Escape' && state.filter) {
    $('filter').value = '';
    filter();
    return;
  }
  const action = KEYS.find(([keys]) => keys.includes(event.key))?.[3];
  if (action && (state.diff || event.key === '?' || event.key === 'o')) {
    event.preventDefault();
    action();
  }
});

function filter() {
  state.filter = $('filter').value.trim();
  if (state.diff) {
    applyFilter();
    follow();
  }
  drawList();
}

// Starting

$('help').append(el('h2', {}, 'Keys'), el('dl', {}, KEYS.flatMap(([, key, text]) => [el('dt', {}, key), el('dd', {}, text)])));
$('help').addEventListener('click', (event) => { if (event.target === $('help')) { $('help').close(); } });
$('star').addEventListener('click', () => favorite(state.repository));
$('pick').addEventListener('click', pick);
$('find').addEventListener('input', drawProjects);
$('projects').addEventListener('toggle', (event) => {
  if (event.newState === 'open') {
    $('find').value = '';
    drawProjects();
    ($('find').hidden ? $('projects').querySelector('.go, #pick') : $('find')).focus();
  }
});
$('keys').addEventListener('click', help);
$('filter').addEventListener('input', filter);
$('choice').addEventListener('click', (event) => { if (event.target.dataset.list) { setList(event.target.dataset.list); } });
$('toggle').addEventListener('click', () => showList($('workspace').hidden));
$('theme').addEventListener('click', () => setTheme(state.theme === 'dark' ? 'light' : 'dark'));
$('layout').addEventListener('click', (event) => { if (event.target.dataset.view) { setView(event.target.dataset.view); } });
scroller.addEventListener('scroll', follow, { passive: true });
$('edge').addEventListener('pointerdown', (event) => {
  event.preventDefault();
  const move = (e) => setWidth(e.clientX);
  $('edge').setPointerCapture(event.pointerId);
  $('edge').addEventListener('pointermove', move);
  $('edge').addEventListener('lostpointercapture', () => $('edge').removeEventListener('pointermove', move), { once: true });
});

let checking = false;
async function check() {
  if (checking || document.hidden || !state.repository) {
    return;
  }
  checking = true;
  try {
    if (await ask({ ask: 'changed' })) {
      await refresh();
    }
    pull();
  } catch {
    // The repository may be busy, the next check says more.
  } finally {
    checking = false;
  }
}
setInterval(check, 2000);

setTheme(state.theme);
setView(state.view);
drawChoice();
setWidth(Number(kept('side', 320)));
showList(true);
start(await ask({ ask: 'start' })).catch((error) => notice(String(error)));
