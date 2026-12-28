'use strict';

const $ = (id) => document.getElementById(id);
const ui = {
  connection: $('connection'), connectionLabel: $('connection-label'),
  refresh: $('refresh'), refreshLabel: $('refresh-label'), checked: $('checked'),
  notice: $('notice'), noticeTitle: $('notice-title'), noticeCopy: $('notice-copy'),
  content: $('content'), latestHeading: $('latest-heading'), latestKind: $('latest-kind'), latestMeta: $('latest-meta'),
  coverageRange: $('coverage-range'), coverageBoundary: $('coverage-boundary'),
  timelineHeading: $('timeline-heading'), eventCount: $('event-count'), timeline: $('timeline'), timelineEmpty: $('timeline-empty'),
  timelineNavigation: $('timeline-navigation'), earlierEvents: $('earlier-events'), latestEvents: $('latest-events'),
  inspector: $('inspector-content'), inspectorHeading: $('inspector-heading'),
  dialog: $('event-dialog'), dialogTitle: $('dialog-title'),
  dialogDescription: $('dialog-description'), detail: $('event-detail'),
  closeDialog: $('close-dialog'), doneDialog: $('done-dialog')
};

// Only these public structural event names can become visible text.
const kinds = Object.freeze({
  accepted: 'Command accepted', promoted: 'Command promoted', steered: 'Steering accepted',
  withdrawn: 'Command withdrawn', resumed: 'Command resumed', branched: 'Branch created',
  tool_settled: 'Tool settled', source: 'Source recorded', answer: 'Answer recorded',
  guest_rejected: 'Guest rejected', batch_rejected: 'Batch rejected', reserved: 'Request reserved',
  response_bound: 'Response bound', not_sent: 'Request not sent',
  replacement_approved: 'Replacement approved', prepared: 'Request prepared',
  calls_accepted: 'Calls accepted', usage: 'Usage recorded', late_usage: 'Late usage recorded',
  guest_waiting: 'Guest waiting', guest_settled: 'Guest settled', guest_complete: 'Guest complete',
  stop_requested: 'Stop requested', failed: 'Activity failed', stopped: 'Session stopped',
  reconciliation_required: 'Reconciliation required', http_429: 'Rate limit reached'
});
const isObject = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);
const positive = (value) => Number.isSafeInteger(value) && value > 0;
const nonnegative = (value) => Number.isSafeInteger(value) && value >= 0;
const isHash = (value) => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);
const isPageToken = (value) => typeof value === 'string' && /^[0-9a-f]{32}$/.test(value);
const publicKind = (kind) => Object.hasOwn(kinds, kind) ? kind : '';
const kindLabel = (kind) => kinds[kind] || 'Activity recorded';

let pollTimer = null;
let sessionRequest = null;
let pageHidden = false;
let traceKey = null;
let selectedPage = null;
let pageInfo = null;
let focusTimelineAfterLoad = false;
let currentReport;
let detailRequest = null;

function node(tag, className, text) {
  const item = document.createElement(tag);
  if (className) item.className = className;
  if (text !== undefined) item.textContent = text;
  return item;
}

function readSnapshot(value, requestedPage) {
  if (!isObject(value) || value.v !== 1 || !isObject(value.trace)) throw new Error('invalid');
  const trace = value.trace;
  if (trace.v !== 1 || trace.kind !== 'trace' || !isHash(trace.blake3) ||
      typeof trace.from_origin !== 'boolean' || typeof trace.through_head !== 'boolean' ||
      !Array.isArray(trace.events) || trace.events.length > 256) throw new Error('invalid');
  let page = null;
  if (value.page === undefined) {
    if (requestedPage !== null || !trace.from_origin || !trace.through_head) throw new Error('invalid');
  } else {
    if (!isObject(value.page) || !isPageToken(value.page.current) ||
        !(value.page.older === null || isPageToken(value.page.older)) ||
        value.page.older === value.page.current) throw new Error('invalid');
    if (!trace.events.length || trace.from_origin !== (value.page.older === null)) throw new Error('invalid');
    if (requestedPage === null ? trace.from_origin || !trace.through_head
        : value.page.current !== requestedPage) throw new Error('invalid');
    page = { current: value.page.current, older: value.page.older };
  }
  const events = trace.events.map((event, index) => {
    if (!isObject(event) || event.seq !== index + 1 || !positive(event.commit) ||
        !(event.turn === null || positive(event.turn)) || typeof event.kind !== 'string' ||
        !(event.links === undefined || (Array.isArray(event.links) &&
          event.links.every((link) => link === null || (positive(link) && link < event.seq))))) {
      throw new Error('invalid');
    }
    return { seq: event.seq, commit: event.commit, turn: event.turn,
      kind: publicKind(event.kind), links: event.links || [] };
  });
  let report = null;
  if (value.report !== null) {
    const input = value.report;
    if (!isObject(input) || !isHash(input.trace) || !Array.isArray(input.repeated) ||
        !input.repeated.every((position, index) => positive(position) &&
          (index === 0 || input.repeated[index - 1] < position)) ||
        !nonnegative(input.total) || input.total < input.repeated.length ||
        typeof input.truncated !== 'boolean' || (!input.truncated && input.total !== input.repeated.length)) {
      throw new Error('invalid');
    }
    report = { trace: input.trace, repeated: input.repeated.slice(),
      total: input.total, truncated: input.truncated };
  }
  return { trace: { events, blake3: trace.blake3,
    fromOrigin: trace.from_origin, throughHead: trace.through_head }, report, page };
}

function readDetail(value, selection) {
  if (!isObject(value) || value.v !== 1 || !isObject(value.event)) throw new Error('invalid');
  const event = value.event;
  if (event.trace !== selection.trace || event.first !== selection.first ||
      typeof event.kind !== 'string' || !Array.isArray(event.observations) ||
      event.observations.length < 2 || event.observations[0] !== selection.first ||
      !event.observations.every((position, index) => positive(position) &&
        (index === 0 || event.observations[index - 1] < position))) throw new Error('invalid');
  return { kind: publicKind(event.kind), observations: event.observations.slice() };
}

function setStatus(next) {
  const messages = {
    connecting: ['Connecting', 'Connecting to the session', 'Waiting for session activity.'],
    stale: ['Updating', 'Returning to latest activity', 'This part of the history is no longer available.'],
    connected: ['Connected', '', ''],
    unavailable: ['Connection lost', 'Session unavailable', 'Activity is hidden while we reconnect.'],
    auth: ['Access unavailable', 'Access unavailable', 'Your session may have expired. Reconnect to try again.'],
    invalid: ['Unavailable', 'Session unavailable', 'The latest response could not be displayed. Reconnecting.'],
    paused: ['Paused', 'Session paused', 'Return to this page to reconnect.']
  };
  const [label, title, copy] = messages[next];
  const failed = ['unavailable', 'auth', 'invalid'].includes(next);
  ui.connection.className = 'connection ' + (failed ? 'unavailable' : next);
  if (ui.connectionLabel.textContent !== label) ui.connectionLabel.textContent = label;
  ui.noticeTitle.textContent = title;
  ui.noticeCopy.textContent = copy;
  ui.refreshLabel.textContent = failed ? 'Reconnect' : 'Refresh';
}

function active() {
  return !pageHidden && document.visibilityState !== 'hidden';
}

function stopSessionRequest() {
  clearTimeout(pollTimer);
  pollTimer = null;
  if (sessionRequest) sessionRequest.abort();
  sessionRequest = null;
}

function closeDetail(restore = true) {
  const selection = detailRequest;
  const wasOpen = ui.dialog.open;
  detailRequest = null;
  if (selection) selection.controller.abort();
  if (wasOpen) ui.dialog.close();
  ui.detail.replaceChildren();
  ui.dialogTitle.textContent = 'Event details';
  ui.dialogDescription.textContent = 'Loading event details.';
  if (restore && wasOpen && active()) {
    const target = selection && selection.opener.isConnected ? selection.opener : ui.inspectorHeading;
    target.focus();
  }
}

function clearView(focusNotice = false) {
  const hadFocus = ui.dialog.open || ui.content.contains(document.activeElement);
  closeDetail(false);
  ui.content.hidden = true;
  ui.notice.hidden = false;
  ui.timeline.replaceChildren();
  ui.inspector.replaceChildren();
  ui.latestKind.textContent = '';
  ui.latestMeta.textContent = '';
  ui.eventCount.textContent = '';
  ui.checked.textContent = '';
  traceKey = null;
  pageInfo = null;
  currentReport = undefined;
  if (focusNotice && hadFocus && active()) ui.noticeTitle.focus();
}

function schedule() {
  clearTimeout(pollTimer);
  if (active()) pollTimer = setTimeout(sync, 3000);
}

function unavailable(reason) {
  stopSessionRequest();
  if (reason === 'auth') selectedPage = null;
  focusTimelineAfterLoad = false;
  clearView(true);
  setStatus(reason);
  schedule();
}

function renderTrace(trace, preserveFocus) {
  const events = trace.events;
  const latest = events[events.length - 1];
  ui.latestKind.textContent = latest ? kindLabel(latest.kind) : 'No activity yet';
  ui.latestMeta.textContent = latest ? `Event ${latest.seq} · Commit ${latest.commit}` +
    (latest.turn === null ? '' : ` · Turn ${latest.turn}`) : 'Waiting for the first event';
  ui.eventCount.textContent = `${events.length} ${events.length === 1 ? 'event' : 'events'}`;
  ui.timelineEmpty.hidden = events.length !== 0;
  const rows = document.createDocumentFragment();
  for (const event of events) {
    const row = node('li', 'event-row');
    row.id = `event-${event.seq}`;
    row.tabIndex = -1;
    row.append(node('span', 'event-index', String(event.seq)));
    const body = node('div', 'event-body');
    const main = node('div', 'event-main');
    main.append(node('h3', '', kindLabel(event.kind)), node('span', 'event-commit', `Commit ${event.commit}`));
    body.append(main);
    const meta = node('div', 'event-meta');
    meta.append(node('span', '', `Event ${event.seq}`));
    if (event.turn !== null) meta.append(node('span', '', `Turn ${event.turn}`));
    body.append(meta);
    if (event.links.length) {
      const links = node('div', 'event-links');
      for (const [index, position] of event.links.entries()) {
        if (position === null) {
          links.append(node('span', 'event-link-unavailable', 'Related event outside this trace'));
        } else {
          const link = node('button', 'event-link', `Related event ${position}`);
          link.id = `event-${event.seq}-link-${index}`;
          link.type = 'button';
          link.addEventListener('click', () => {
            const target = $(`event-${position}`);
            if (target) {
              target.scrollIntoView({ block: 'center' });
              target.focus({ preventScroll: true });
            }
          });
          links.append(link);
        }
      }
      body.append(links);
    }
    row.append(body);
    rows.append(row);
  }
  const focused = ui.timeline.contains(document.activeElement) && document.activeElement.id;
  ui.timeline.replaceChildren(rows);
  if (focused) {
    const target = preserveFocus ? $(focused) : null;
    (target || ui.timelineHeading).focus({ preventScroll: true });
  }
}

function renderCoverage(trace, page) {
  ui.latestHeading.textContent = selectedPage === null ? 'Latest activity' : 'Activity on this page';
  ui.timelineHeading.textContent = selectedPage === null ? 'Activity timeline' : 'Earlier activity';
  if (trace.fromOrigin && trace.throughHead) {
    ui.coverageRange.textContent = 'Full session history';
    ui.coverageBoundary.textContent = 'Through the latest commit';
  } else if (trace.throughHead) {
    ui.coverageRange.textContent = 'Latest part of session';
    ui.coverageBoundary.textContent = 'Earlier events not shown';
  } else if (trace.fromOrigin) {
    ui.coverageRange.textContent = 'Beginning of session';
    ui.coverageBoundary.textContent = 'Later events not shown';
  } else {
    ui.coverageRange.textContent = 'Part of session history';
    ui.coverageBoundary.textContent = 'Earlier and later events not shown';
  }
  ui.timelineNavigation.hidden = page === null;
  ui.earlierEvents.disabled = !page?.older;
  ui.latestEvents.disabled = selectedPage === null;
}

function renderReport(report) {
  const fragment = document.createDocumentFragment();
  const summary = node('div', 'inspector-summary');
  if (!report) {
    summary.append(node('strong', '', 'No report available'),
      node('p', '', 'A delivery check has not been provided.'));
  } else {
    const label = report.total === 1 ? 'repeated event' : 'repeated events';
    summary.append(node('strong', '', `${report.total} ${label}`));
    const description = report.truncated ?
      `Showing ${report.repeated.length} of ${report.total} positions.` :
      report.total ? 'Select a first observation to inspect it.' : 'No repeated deliveries found.';
    summary.append(node('p', '', description));
  }
  fragment.append(summary);
  if (report && report.repeated.length) {
    fragment.append(node('p', 'repeat-heading', 'FIRST OBSERVATION'));
    const list = node('ul', 'repeat-list');
    for (const position of report.repeated) {
      const item = node('li');
      const button = node('button', 'repeat-button');
      button.type = 'button';
      button.setAttribute('aria-label', `Open repeated event at position ${position}`);
      button.append(node('span', 'repeat-number', String(position)));
      const copy = node('span');
      copy.append(node('span', 'repeat-title', `Position ${position}`),
        node('span', 'repeat-subtitle', 'View observations'));
      button.append(copy, node('span', 'repeat-arrow'));
      button.addEventListener('click', () => openDetail(position, button));
      item.append(button);
      list.append(item);
    }
    fragment.append(list);
  }
  ui.inspector.replaceChildren(fragment);
}

function applySnapshot(snapshot) {
  ui.notice.hidden = true;
  ui.content.hidden = false;
  renderCoverage(snapshot.trace, snapshot.page);
  // Different windows can have identical event shapes. Local row IDs are
  // stable across appends only while the whole trace fits on one page.
  const nextTraceKey = snapshot.trace.blake3 + (snapshot.page?.current || '');
  if (nextTraceKey !== traceKey) {
    renderTrace(snapshot.trace, !pageInfo && !snapshot.page);
    traceKey = nextTraceKey;
  }
  pageInfo = snapshot.page;
  if (currentReport === undefined || currentReport?.trace !== snapshot.report?.trace) {
    const restoreFocus = ui.dialog.open || ui.inspector.contains(document.activeElement);
    closeDetail(false);
    currentReport = snapshot.report;
    renderReport(currentReport);
    if (restoreFocus && active()) ui.inspectorHeading.focus();
  }
  setStatus('connected');
  ui.checked.textContent = `Checked ${new Date().toLocaleTimeString([], { hour: 'numeric', minute: '2-digit', second: '2-digit' })}`;
  if (focusTimelineAfterLoad && active()) {
    focusTimelineAfterLoad = false;
    ui.timelineHeading.focus();
  }
}

async function get(path, controller, headers = {}) {
  const timeout = setTimeout(() => controller.abort(), 10000);
  try {
    const response = await fetch(path, {
      headers: { 'X-Kaji-View': '1', ...headers }, cache: 'no-store',
      credentials: 'same-origin', redirect: 'error', signal: controller.signal
    });
    if (!response.ok) throw new Error('request failed', { cause: response.status });
    return await response.json();
  } finally {
    clearTimeout(timeout);
  }
}

function failedRequest(error) {
  unavailable([401, 403].includes(error.cause) ? 'auth' : 'unavailable');
}

async function sync() {
  if (!active() || sessionRequest) return;
  clearTimeout(pollTimer);
  const controller = new AbortController();
  sessionRequest = controller;
  const requestedPage = selectedPage;
  try {
    const headers = requestedPage === null ? {} : { 'X-Kaji-Page': requestedPage };
    const data = await get('/api/session', controller, headers);
    if (sessionRequest !== controller || !active()) return;
    try { applySnapshot(readSnapshot(data, requestedPage)); } catch { unavailable('invalid'); }
  } catch (error) {
    if (sessionRequest === controller && active()) {
      if (error.cause === 410 && requestedPage !== null) {
        const restoreFocus = focusTimelineAfterLoad || ui.dialog.open || ui.content.contains(document.activeElement);
        stopSessionRequest();
        selectedPage = null;
        clearView(true);
        focusTimelineAfterLoad = restoreFocus;
        setStatus('stale');
        sync();
      } else {
        failedRequest(error);
      }
    }
  } finally {
    if (sessionRequest === controller) {
      sessionRequest = null;
      schedule();
    }
  }
}

function navigatePage(page) {
  if (!active()) return;
  stopSessionRequest();
  selectedPage = page;
  clearView(true);
  focusTimelineAfterLoad = true;
  setStatus('connecting');
  sync();
}

function renderDetail(event, trace) {
  const grid = node('div', 'detail-grid');
  const kind = node('div');
  kind.append(node('p', 'detail-label', 'Activity'), node('p', 'detail-value', kindLabel(event.kind)));
  const reference = node('div');
  reference.append(node('p', 'detail-label', 'Trace'), node('p', 'detail-value trace-value', trace));
  const positions = node('div');
  positions.append(node('p', 'detail-label', 'Observation positions'));
  const list = node('ul', 'observations');
  for (const position of event.observations) list.append(node('li', '', String(position)));
  positions.append(list);
  grid.append(kind, reference, positions);
  ui.detail.replaceChildren(grid);
}

async function openDetail(first, opener) {
  if (!currentReport || !currentReport.repeated.includes(first) || !active()) return;
  closeDetail(false);
  const selection = { first, trace: currentReport.trace, opener, controller: new AbortController() };
  detailRequest = selection;
  ui.dialogTitle.textContent = `Position ${first}`;
  ui.dialogDescription.textContent = 'Loading event details.';
  ui.dialog.showModal();
  ui.closeDialog.focus();
  try {
    const data = await get(`/api/event/${first}`, selection.controller, { 'X-Kaji-Trace': selection.trace });
    if (detailRequest !== selection || !active()) return;
    try {
      const event = readDetail(data, selection);
      ui.dialogDescription.textContent = 'This event was observed at these positions.';
      renderDetail(event, selection.trace);
    } catch (_) {
      ui.dialogDescription.textContent = 'Details do not match this report. Close and refresh to try again.';
    }
  } catch (error) {
    if (detailRequest === selection && active()) failedRequest(error);
  }
}

ui.refresh.addEventListener('click', sync);
ui.earlierEvents.addEventListener('click', () => {
  if (pageInfo?.older) navigatePage(pageInfo.older);
});
ui.latestEvents.addEventListener('click', () => {
  if (selectedPage !== null) navigatePage(null);
});
ui.closeDialog.addEventListener('click', () => closeDetail());
ui.doneDialog.addEventListener('click', () => closeDetail());
ui.dialog.addEventListener('cancel', (event) => { event.preventDefault(); closeDetail(); });
ui.dialog.addEventListener('close', () => { if (!ui.dialog.open && detailRequest) closeDetail(); });
function visibilityChanged() {
  if (active()) {
    if (traceKey === null) setStatus('connecting');
    sync();
  } else {
    stopSessionRequest();
    focusTimelineAfterLoad = false;
    clearView();
    setStatus('paused');
  }
}

document.addEventListener('visibilitychange', visibilityChanged);
window.addEventListener('pagehide', () => { pageHidden = true; visibilityChanged(); });
window.addEventListener('pageshow', () => { pageHidden = false; visibilityChanged(); });
window.addEventListener('online', sync);
if (active()) sync();
