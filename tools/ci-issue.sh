#!/usr/bin/env bash
# Tells of a failed scheduled run in an issue: nobody looks at a red run of a
# schedule by himself. One issue for one title: while it is open, the next
# failure becomes a comment of it.
#
#   GH_TOKEN=... GH_REPO=owner/name tools/ci-issue.sh TITLE BODY.md
#
# Needs gh and a token that may write issues.
set -euo pipefail
title=${1:?title}
body=${2:?file with the text}
number=$(gh issue list --state open --limit 200 --json number,title |
    python3 -c '
import json, sys
print(next((str(i["number"]) for i in json.load(sys.stdin) if i["title"] == sys.argv[1]), ""))
' "$title")
if [[ -n $number ]]; then
    gh issue comment "$number" --body-file "$body"
else
    gh issue create --title "$title" --body-file "$body"
fi
