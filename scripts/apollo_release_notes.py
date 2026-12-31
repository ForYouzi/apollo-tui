"""Build Apollo's GitHub Release body in CI; no generated file is written."""
import base64
import html
import json
import os
import re
import subprocess
from datetime import datetime

REPO = 'apollo-dev-tools/apollo-tui'
TAG = re.compile(r'v(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}')
LEGACY_STABLE = {'apollo-v0.1.1', 'apollo-v0.1.3'}
# Files that every release has. Releases up to v0.5.8 also have one for Intel Macs.
PLATFORMS = ('macos-aarch64', 'linux-aarch64', 'linux-x86_64')
LOCAL = rf'(?:#(\d+)|(?:{REPO}#|https://github\.com/{REPO}/issues/)(\d+))'
REFS = re.compile(rf'(?im)^\s*(?:refs?|fix(?:es|ed)?|clos(?:e[sd]?)|resolv(?:e[sd]?))\s*:?\s+({LOCAL}(?:(?:\s*[,;]\s*|\s+and\s+|[ \t]+){LOCAL})*)(?![\w/])')
# What people read about each file, in the order of the page.
DOWNLOADS = (('macOS (Apple silicon)', 'macos-aarch64'), ('Linux (x86_64)', 'linux-x86_64'),
             ('Linux (arm64)', 'linux-aarch64'), ('Windows (x86_64)', 'windows-x86_64'))
INSTALL = f'''Install or update on macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/{REPO}/master/install.sh | sh
```

On Windows, in PowerShell or Command Prompt:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/{REPO}/master/install.ps1 | iex"
```

The programs have no signature of Apple or Microsoft, so the system can ask before it opens a file from the browser.'''
CLOSING = '''query($number:Int!,$endCursor:String) { repository(owner:"apollo-dev-tools",name:"apollo-tui") {
  pullRequest(number:$number) { closingIssuesReferences(first:100,after:$endCursor) {
    nodes { number repository { nameWithOwner } } pageInfo { hasNextPage endCursor }
  } } } }'''


def output(*args):
    return subprocess.check_output(args, text=True, encoding='utf-8').strip()


def pages(endpoint):
    return [row for page in json.loads(output('gh', 'api', '--paginate', '--slurp', f'repos/{REPO}/{endpoint}')) for row in page]


def closing(number):
    data = json.loads(output('gh', 'api', 'graphql', '--paginate', '--slurp', '-f', 'query='+CLOSING, '-F', f'number={number}'))
    return {n['number'] for page in data for n in page['data']['repository']['pullRequest']['closingIssuesReferences']['nodes']
            if n['repository']['nameWithOwner'].casefold() == REPO.casefold()}


def timestamp(value):
    return datetime.fromisoformat(value.replace('Z', '+00:00'))


def references(body):
    return {int(a or b) for match in REFS.finditer(body or '') for a,b in re.findall(LOCAL, match[1], re.I)}


# GitHub makes links of these by itself: @name, #12, GH-12, a URL and www.
LINKS = re.compile(r'(?i)(@|#|\bGH-)(?=\w)|(:)(?=//)|(\bwww)(?=\.)')


def plain(text):
    # An invisible sign that breaks no line keeps the text as it reads, without a link.
    text = LINKS.sub('\\g<0>\u2060', ' '.join(text.split()))
    return re.sub(r'([\\`*_\[\]~])', r'\\\1', html.escape(text, quote=False))


def item(row, kind):
    title = plain(row['title'])
    n = int(row['number'])
    return f'- [#{n}](https://github.com/{REPO}/{kind}/{n}) {title}'


def news(tag, milestones):
    """The description of the milestone, which is written for people."""
    found = [row for row in milestones if row['title'] == tag]
    if len(found) != 1:
        raise ValueError(f'{len(found)} milestones are called {tag}')
    text = (found[0]['description'] or '').replace('\r\n', '\n').strip()
    # With `#`, with a line below it, or as HTML.
    if re.search(r'(?mi)^ {0,3}#{1,2}(?:\s|$)|^.*\S.*\n {0,3}(?:=+|-+)[ \t]*$|<h[12]\b', text):
        raise ValueError('the description of the milestone has a heading of its own')
    return text


def downloads(tag):
    base = f'https://github.com/{REPO}/releases/download/{tag}'
    names = [(what, f'apollo-{tag[1:]}-{platform}.zip') for what, platform in DOWNLOADS]
    names.append(('Checksums', 'SHA256SUMS'))
    return '\n'.join(f'- {what}: [{name}]({base}/{name})' for what, name in names) + '\n\n' + INSTALL


def change(subject):
    """A squashed commit has the number of its pull request at the end."""
    match = re.fullmatch(r'(.*\S)\s+\(#(\d+)\)', subject)
    if not match:
        return f'- {plain(subject)}'
    return f'- {plain(match[1])} ([#{match[2]}](https://github.com/{REPO}/pull/{match[2]}))'


def verification(sha):
    return f'''- The lints and the test suite passed on Linux for commit `{sha[:12]}`, with a real apollo-core.
- GitHub built every program from this commit. Each printed its version and commit on its own system before it was uploaded.
- Each archive was checked again before the release: its files, its architecture and the commit inside the program, and for macOS and Linux the oldest system it runs on. `SHA256SUMS` comes from these files.'''


def generate(sha, tag, cutoff, get_pages=pages, get_closing=closing):
    if not TAG.fullmatch(tag) or not re.fullmatch('[0-9a-f]{40}', sha):
        raise ValueError('invalid tag or revision')
    # First-parent boundaries avoid accidentally importing unrelated upstream PRs.
    chain = output('git','rev-list','--first-parent',sha).splitlines()
    position = {commit:i for i,commit in enumerate(chain)}
    candidates = []
    for release in get_pages('releases?per_page=100'):
        prev = release['tag_name']
        if (prev == tag or not (TAG.fullmatch(prev) or prev in LEGACY_STABLE)
                or release['draft'] or release['prerelease'] or not release['published_at']
                or timestamp(release['published_at']) >= cutoff):
            continue
        # An inherited upstream v-tag is not an Apollo release boundary.
        version = prev.removeprefix('apollo-')[1:]
        expected = {'SHA256SUMS', *(f'apollo-{version}-{platform}.zip' for platform in PLATFORMS)}
        if not expected.issubset(asset['name'] for asset in release['assets']):
            continue
        commit = output('git','rev-parse','--verify',f'refs/tags/{prev}^{{commit}}')
        if commit in position:
            candidates.append((position[commit], -timestamp(release['published_at']).timestamp(), prev, release['published_at']))
    stop, _, previous, published = min(candidates) if candidates else (len(chain), 0, None, None)
    shipped = set(chain[:stop])
    referenced, closed_by_pr = set(), set()
    for pr in get_pages('pulls?state=closed&base=master&per_page=100'):
        if (pr['merged_at'] and pr['base']['ref']=='master' and pr['base']['repo']['full_name'].casefold()==REPO.casefold()
                and pr['merge_commit_sha'] in shipped and timestamp(pr['merged_at']) <= cutoff):
            referenced.update(references(pr['body']))
            closed_by_pr.update(get_closing(pr['number']))
    # A closing link or exact version milestone attributes the issue even if it
    # was closed while the preceding release was still building. A plain Refs
    # line can describe a historical follow-up, so also bound it by publication.
    issues = []
    milestones = {tag, f'apollo {tag}'}
    for issue in get_pages('issues?state=closed&per_page=100'):
        if ('pull_request' in issue or issue['state'] != 'closed'
                or issue['state_reason'] != 'completed' or not issue['closed_at']):
            continue
        closed = timestamp(issue['closed_at'])
        if closed > cutoff:
            continue
        n = issue['number']
        belongs = n in closed_by_pr or (issue['milestone'] or {}).get('title') in milestones
        if belongs or (n in referenced and (not published or closed > timestamp(published))):
            issues.append(issue)
    resolved = '\n'.join(item(row, 'issues') for row in sorted(issues, key=lambda row: row['number']))
    subjects = output('git', 'log', '--first-parent', '--format=%s', f'{previous}..{sha}' if previous else sha)
    changes = '\n'.join(map(change, subjects.splitlines())) or 'None.'
    if previous:
        changes += f'\n\n[Compare changes](https://github.com/{REPO}/compare/{previous}...{tag})'
    sections = [("What's new", news(tag, get_pages('milestones?state=all&per_page=100'))),
                ('Downloads', downloads(tag)),
                ('Resolved issues', resolved or 'None.'),
                (f'Changes since {previous}' if previous else 'Changes', changes),
                ('Verification', verification(sha))]
    return '\n\n'.join(f'## {title}\n\n{text}' for title, text in sections if text)


def main():
    if os.environ['GITHUB_REPOSITORY'] != REPO:
        raise ValueError('not the Apollo fork')
    run_id = int(os.environ['GITHUB_RUN_ID'])
    sha = os.environ['GITHUB_SHA']
    run = json.loads(output('gh', 'api', f'repos/{REPO}/actions/runs/{run_id}'))
    if run['head_sha'] != sha:
        raise ValueError('workflow run SHA differs from the requested revision')
    tag = os.environ.get('TAG') or 'v' + os.environ['VERSION'].removesuffix('-dryrun')
    body = generate(sha, tag, timestamp(run['created_at'])).encode()
    if len(body) > 60000:
        raise ValueError('generated notes too large; refusing a partial release description')
    if os.environ.get('GITHUB_EVENT_NAME') == 'push':
        # Protect the output protocol and shell from untrusted PR/issue titles.
        with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='ascii') as stream:
            print('body_b64=' + base64.b64encode(body).decode('ascii'), file=stream)
    print(f'Generated release description for {sha[:12]} ({len(body)} bytes).')


if __name__ == '__main__':
    main()
