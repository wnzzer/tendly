# Browser suite

The app driven as a person uses it: a real gateway, the built page, a headless
Chrome. Each file starts its own gateway (`harness.mjs`) with a fresh state
directory, a free port and a small Git repository as its workspace. Claude
Code, Codex and Pi are the synthetic clients in
`tests/fixtures`, so no account, model or network is used.

```sh
pnpm test:e2e                                  # builds the page and server, then runs every *.e2e.mjs
node --test tests/e2e/canvas.e2e.mjs           # one file, against what is already built
TENDLY_E2E_SERVER=/path/to/tendly-server …     # a release binary, with its own page and bridge
TENDLY_E2E_WEB_DIR=/path/to/dist …             # another build of the page
TENDLY_E2E_CHROME=/path/to/chrome …            # another Chrome (default: /Applications/Google Chrome.app)
TENDLY_E2E_KEEP=1 …                            # keep the gateway's directory for a look afterwards
```

`node tests/e2e/motion-preview.mjs [port]` serves the motion preview
(`apps/web/ui-motion.html`, default port 5199) on fixtures alone, without a
gateway; Ctrl-C ends it. `motion.e2e.mjs` runs against the same page.

`node tests/e2e/cleanup-preview.mjs` starts a real gateway on a temporary
repository where a dozen tickets have ended, one worktree in each state, to try
deleting and cleaning up by hand; Ctrl-C ends it and removes everything.
`git-preview.mjs` is the same for a repository that has grown, with the
clean-up's answers made up. `worktree-cleanup.e2e.mjs` and
`git-worktrees.e2e.mjs` run against them.

The browser runs headless and never takes a window. The gateway is stopped by
its own PID, so a gateway running on this machine for real is left alone.

A test seeds what it needs through the API (`seed`, `setLayout`), then works
only through the page. `browser.errors` collects uncaught page errors, console
errors and failed requests; most tests end by asserting it is empty.

The fixture clients answer by scenario: a message reading `approve`, `ask`,
`write`, `hold`, `fail`, `subagent`… makes Claude's stand-in behave that way
(see the `switch` in `claude-cli.mjs`); anything else is answered "Hello 🦊".

## First open

`first-open.e2e.mjs` opens an instance with nothing in it, desktop and phone,
light and dark, and follows what it offers until a first message is answered. It
also records every frame of the start: no button may show and go again.
`TENDLY_E2E_SHOTS=dir` saves a picture of each step.

## Focused fields

`session-badge.e2e.mjs` puts a session in every state beside fifteen finished
ones and checks that only the one at work breathes, wherever it is shown.

`input-focus.e2e.mjs` focuses every text field it can reach, with the mouse and
the keyboard, light and dark, on a desktop and a phone, and checks that only its
outermost border changes (the rule is in `docs/ui-design.md`, 输入框聚焦; the
measuring is in `field-focus.mjs`). Run it for any change to a field's style. A
new dialog or page with a field needs a test here that opens it.
`TENDLY_E2E_SHOTS=dir` saves a picture of each field at rest and focused,
`TENDLY_E2E_FAILURES=dir` only of what is wrong, `TENDLY_E2E_FIELDS=1` lists
them. CI runs this file and the next one (the `input-focus` job of `check.yml`),
so both have to pass on Linux as well: `pnpm test:input-focus`.

## Interaction

`interaction.e2e.mjs` opens every page and every dialog and checks these things:
rows can be clicked at their left, middle and right; nothing on show moves when
slow answers come in or a row is opened; the focus is somewhere after each
action and each Esc; what was pressed is what looks busy; a box or switch whose
write was answered with a 500 shows what the server holds, and says once what
did not happen; on a phone (390 and 320 wide) what can be pressed takes a finger
on 40 by 40, and no two such areas overlap; a menu stays in the window at any
width, and the focus goes to its row, or the one beside it. The rules are in
`docs/ui-design.md`, 5.0.1, the measuring in `interaction.mjs`. It compares
places and order, never milliseconds.

Pages come from `router.ts`. A dialog has to be in `DIALOGS`, with how to open
it or why it cannot be; `interaction-coverage.test.mjs` in the unit tests fails
for one that is not. Add an action to the `actions` group when it changes what
is on show or writes to the server, and to `FAILS` there if it is a box or a switch
that writes as it is pressed. What a phone shows besides pages and dialogs goes in
`PHONE_VIEWS`, and what has to be smaller than 40 by 40 in `SMALL`, with why.

`pnpm test:interaction` runs all of it, in about a minute;
`node --test --test-name-pattern="dialog GitPrompt" tests/e2e/interaction.e2e.mjs`
runs one check. `TENDLY_E2E_SHOTS=dir` keeps a picture of each page that failed. If one fails only on a busy machine, run it alone.

## Loading

`load-shift.e2e.mjs` records every frame's place of what is on show in the
worktrees, the file tree, the controls under the message box and Preferences,
System, Usage and Machines while answers come in a second late, one after
another: more than 8px fails.

## Git history

`git-history.e2e.mjs` opens a commit with 28 branches and a hunk with a long
header, on a desktop, in a pane of 300 pixels and on a phone: the subject stays
in view and the hunk's buttons overlap none of its words.

## What waits for the person

`waiting-once.e2e.mjs` has twelve things wait at a super agent (work to accept,
questions, blocked workers, a plan, approvals) and checks that they are listed in
one place at a time, that the top, the ticket panel and the sidebar show the same
number, that the number leads to each of them, folded or filtered away as they
may be, and that a requirement folds with the shared motion. Run it for any
change to the panel or to what counts as waiting.

## Toasts

`toast-place.e2e.mjs` puts a ticket's toast and a plain one on the page and
checks that they overlap neither each other nor the composer, an approval's
buttons or a dialog's: one pane, a split, a phone, its keyboard and its dialogs,
light and dark. The measuring is in `toast-trouble.mjs`.

Tickets on another machine run on two paired gateways, each with its own state,
port and clone. `remote-run.e2e.mjs` carries tickets through (code and report
come back, a conclusion, a start whose answer is lost, a cancel, a ticket that
stays here, a machine that is too old), and `remote-recovery.e2e.mjs` kills the
machine at work with SIGKILL and goes on, sends out anew or cancels.
`remote-rig.mjs` pairs the two through a small proxy that can be unplugged or
lose an answer. `TENDLY_E2E_OLD_SERVER` names a build from before tickets ran
elsewhere for the last case of the first. `remote-ticket.e2e.mjs` checks how
such tickets look; its lost pairing, unconfirmed message, long absence and failed
fetch are put into the server's answer. All save pictures to `TENDLY_E2E_SHOTS`.

`machine-agents.e2e.mjs` lists the super agents of paired machines in the
sidebar and opens one in its own machine's window, desktop and phone: signed in
once, a machine that is away, one that does not allow it, a browser that does not
get there, and an older version (`TENDLY_E2E_OLD_SERVER`, else one made to look it).

`borrowed-link.e2e.mjs` uses a machine that only calls, over the connection it
keeps: what can be done there, six conversations at once, the line cut or
silent, either side started again, a ticket, and a grant made smaller.
`borrowed-link-versions.mjs` pairs that machine as 0.1.177 did and updates one
or both in place. It is not run with the others, for `TENDLY_E2E_OLD_SERVER`
has to name that program; its first lines say how to get it.
