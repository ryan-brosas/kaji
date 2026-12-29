# Follow one session in a browser

Use the opt-in Linux Hub to watch a local session from a phone or desktop.
You can see event kinds, the order of commits, and links between events.
You can also open repeated deliveries in an optional Inspector report.
Only the CLI owner can advance the session.

## Prepare an authenticated gateway

Use a dedicated HTTPS origin with a trusted reverse proxy running as the
same Linux user as Kaji. The proxy authenticates the browser. Kaji accepts
one exact viewer name for one session. **Anyone who can connect to the
Unix socket can assert that identity.** Keep the socket and its parent
under the operator's control, outside the checkout and session state.
Do not forward the socket through an unauthenticated endpoint.

Configure the gateway before starting Kaji.

1. Require a valid browser session on every request. Use a Secure,
   HttpOnly, same-site cookie and check expiry and device revocation.
2. Discard any client-supplied `X-Kaji-Viewer` headers. Set one
   `X-Kaji-Viewer` to the authenticated account name. Strip cookies
   and authorization headers before forwarding the request.
3. Forward only GET requests on this origin to `hub.sock`. Preserve
   `Host`, `Origin`, `Sec-Fetch-Site`, `X-Kaji-View`, `X-Kaji-Page`,
   `X-Kaji-Trace` and `Last-Event-ID`. For streaming clients, disable
   response buffering on `/api/events` and bound connection lifetimes.
   Keep request and connection limits at the gateway. Disable caching,
   response logging, and logging of private headers.
4. Allow the viewer to see activity across **all branches** of the
   selected session. Use a different session if this is too broad.

## Start the viewer

Build with `--features hub` in the [installation procedure](inspect.md#install-a-private-copy).
This includes `inspect`. The [terminal panel](inspect.md#inspect-repeated-events-in-the-terminal)
has its own feature. Use a private parent directory you control.
Choose a new directory name for the socket. Kaji refuses existing paths.

```sh
"$bin" hub "$id" --state-dir "$state" \
	--socket-dir "$trial/view" --origin https://hub.example --viewer alice
```

Use the HTTPS origin as the browser sends it. Use a lowercase host and
omit port 443 and the trailing slash. Include any nonstandard port.
Kaji rejects an origin the browser would rewrite.
The account name accepts up to 128 ASCII letters,
digits, dots, hyphens, underscores, or `@` signs.

Wait for `ready`. Route the dedicated origin to `$trial/view/hub.sock`.
Open the origin in the browser. The viewer refreshes the visible page
every three seconds. Each refresh verifies the history again. It sends
no session commands and cannot repeat an accepted action.

## Read an earlier page

The timeline opens at the latest activity. If the session spans several
pages, select **Earlier events** to read the preceding page. The page
stays in place as the CLI adds events. Select **Latest** to follow the
session again.

Event, commit, and turn numbers start over on each page. A related event
outside the page has no link. Check **Trace coverage** to see which
part of the session you have open.

After a disconnect, the browser requests the same page again. The Hub
keeps the 64 most recent page references in memory. If the reference
expires or the Hub restarts, the browser returns to the latest activity.

## Resume a structural event stream

Programmatic clients can send `GET /api/events` through the same authenticated
gateway with `X-Kaji-View: 1`. Use a client that can set this header and
parse server-sent events. The browser UI still polls the session endpoint
for pinned pages and Inspector updates.

1. Start without `Last-Event-ID`. The first event is a `snapshot` of the
   latest bounded trace. Its `id` is an opaque, private resume position.
2. Read `updates` events in order. Each carries up to 32 events after the
   last position. The data in either frame is one [structural trace](inspect.md#export-a-structural-trace).
   Numbers and links are local to that frame. Ignore comment lines.
3. Save each complete frame and its ID together. Discard a partial frame.
   After disconnect or normal closure, send the last applied ID as
   `Last-Event-ID`. A resumed response omits the snapshot. It can contain
   only comments if the session has not changed.

The Hub checks for commits every half second while the client reads. It
stops producing frames after two seconds. The gateway must authenticate
each reconnect. Two concurrent streams have separate capacity from the
four ordinary reads. On HTTP 503, back off before retrying. On HTTP 410,
discard the old position and start with a fresh snapshot. The last 64
distinct stream positions expire on eviction or Hub restart. They cannot
serve as page references. Omit `X-Kaji-Page` and `X-Kaji-Trace`.

The two-second window limits frame production. A gateway can still
have buffered data to deliver after that window. Apply a downstream
write timeout and resume from the last event the viewer fully applied.

The stream carries committed structural activity only. It cannot deliver
Inspector details, acknowledge work or control the session.

## Inspect repeated deliveries

For the Inspector, add `--inspector < cursors.json` to the command at
startup. Use a [private delivery list](inspect.md#check-repeated-event-deliveries)
from the same session. The report stays pinned while the session grows.
Its numbers are one-based positions in the supplied list. Timeline
numbers refer to events in the journal. Opening a position checks the
report handle and verifies the source again. The report handle can
correlate views. Keep it private.

Send SIGHUP to the Hub process to revoke its Inspector grant. The next
refresh closes any open detail and keeps the timeline. Restart the Hub
to install a new report. Stop the Hub with Ctrl-C or SIGTERM. On a clean
exit it removes its socket and empty directory. After an abnormal exit,
use a fresh path and check ownership before cleaning up any old socket.

## Limits

The Hub uses [structural trace v1](inspect.md#export-a-structural-trace).
It excludes question and answer text, file paths, private identifiers,
and raw cursors. Counts, event kinds, and relationships still reveal
activity. Each page holds up to 256 events and 64 KiB of trace JSON.
The Hub rejects an unreadable journal or a page that cannot fit even
one event. The CLI trace export keeps its existing limits.

The gateway checks access on each new request. Removing access cannot
recall already delivered data or stop a response in flight. Stop the
Hub to end the local viewer. There is no public listener, built-in
login, live token stream, approval, steering, or worker control.
