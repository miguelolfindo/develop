# Instructions for AI assistants working on Develop

## Hard rule: documentation is updated for every release

Before any release is tagged, **all** documentation must be brought up to date with every change
since the previous release: `RELEASE_NOTES.md`, `docs/USER-GUIDE.md`, `README.md`, and, when the
MCP server changed, `docs/MCP.md` and `docs/develop-skill/SKILL.md`. Check every statement against
the code or the running app. Follow [RELEASING.md](RELEASING.md) step by step. The release workflow
enforces this and fails without it; do not work around the check.

## Hard rule: nothing that forces other people into the owner's setup

The owner's words: "we need to remove all hard coding that will affect other users. We cannot
force them into a setup they did not want." Develop and Develop server must not assume the
owner's machines, file server, folders or accounts: no fixed paths or share names, core or thread
counts, memory or disk sizes, graphics card, camera model, network address or folder layout.
Each such value is worked out on the user's machine, chosen by the user, or a sensible default
they can change, and the setup notes say what can be changed. Check new code and setup files
for this before every commit.

## Hard rule: never change what star ratings mean

The owner's words: "Don't mess with star ratings meanings. People have different ways of using
them. If we need a rejected one, we need a new one for that. Not from the stars." Develop never
gives a star count a fixed meaning (such as 1 star for a reject or 4 for a keeper). Anything that
sets stars by itself uses the number of stars the user chose for it, is off until they turn it on,
and never changes stars someone already gave. A reject is its own mark, separate from the stars.

## Hard rule: shared unless the owner says otherwise

Develop runs on computers, on a server and on phones. What more than one of them needs (rules,
matching, counting, order, wording, file formats, calculations) is written once, in `core`,
`engine` or `phones`, and used by all. Only what belongs to one platform, such as drawing its
screens or reading its own photo library, is written for that platform.

Before building or changing a function, any assistant session checks with the session that looks
after the shared code whether it is shared or specific, and waits for the answer. That session
objects when something that should be shared is being written in one app. When it can't be
reached, ask the owner, who decides. Only the owner can override this rule.

## Hard rule: the desktop's look and use go through the UI/UX session

The owner's words: "From now on, all new features pass through that session." Before a new
feature of the desktop app is built, or how one looks or works is changed, any assistant session
asks the session that looks after the desktop's look and use ("Develop desktop UI/UX") where it goes, what it is called
and how it behaves, and waits for the answer. When it can't be reached, ask the owner, who
decides. (Whether code is shared is a separate question, for the rule above.)

## Other rules

- Commit and push only when the owner asks. Ask before publishing a release, and ask which version
  number to use if it is not obvious.
- Release notes and user documentation are for photographers: plain words, no jargon.
- Test with scratch copies of photos and a scratch settings folder (`APPDATA` pointing elsewhere),
  never the owner's real photo library or settings.
