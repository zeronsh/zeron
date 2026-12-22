"""Lane 28: browser review links (audit 208-212).

New overlay modules (copied before integration):
  engine/review_share.luau   access model, publishing, HTTP handler
  engine/review_web.luau     the browser page, script and stylesheet
  engine/ext/p28_review.luau service calls (review_http, share_*)
  tab/review_link.luau       owner panel
  tab/ext/p28_review.luau    palette rows and the empty-selection inspector

This module only adds the owner panel to the Prototype panel's Review
section and points the agent guide at review links. Contract:
reports/review.md in the swarm root. The loopback server is the host CLI
`zeron plugin design-review` (apps/zeron/src/plugin_cli.rs).
"""

ANCHOR = 'action("lab-merge-review","Merge comments…",function() Lab.merge(props.source) end),'
PANEL = ANCHOR + '''
        require("./review_link").Panel({L=props.L, source=props.source}),'''

GUIDE_ANCHOR = "### Review\nUse a local .zreview file to exchange feedback. Do not publish the prototype.\n"
GUIDE = GUIDE_ANCHOR + (
    "A person can also publish a read-only browser review link from the Review section "
    "(served only on 127.0.0.1 by `zeron plugin design-review`). Never publish or share one yourself. "
    "Comments from that page arrive as ordinary pins whose author ends in (guest, unverified) or (invited).\n")


def apply(root, patch):
    for need in ("engine/review_share.luau", "engine/review_web.luau", "engine/ext/p28_review.luau",
                 "tab/review_link.luau", "tab/ext/p28_review.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    share = (root / "tab/share.luau").read_text()
    if 'require("./review_link")' not in share:
        patch(root, "tab/share", [(ANCHOR, PANEL)])
    guide = (root / "engine/guide_text.luau").read_text()
    if GUIDE_ANCHOR in guide and "design-review" not in guide:
        patch(root, "engine/guide_text", [(GUIDE_ANCHOR, GUIDE)])
