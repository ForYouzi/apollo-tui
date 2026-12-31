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


def item(row, kind):
    title = html.escape(' '.join(row['title'].split()), quote=False)
    title = re.sub(r'([\\`*_\[\]~])', r'\\\1', title).replace('@', '&#64;')
    n = int(row['number'])
    return f'- [#{n}](https://github.com/{REPO}/{kind}/{n}) {title}'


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
    referenced, closed_by_pr, prs = set(), set(), []
    for pr in get_pages('pulls?state=closed&base=master&per_page=100'):
        if (pr['merged_at'] and pr['base']['ref']=='master' and pr['base']['repo']['full_name'].casefold()==REPO.casefold()
                and pr['merge_commit_sha'] in shipped and timestamp(pr['merged_at']) <= cutoff):
            prs.append(pr)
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
    def section(title, rows, kind):
        entries = [item(row, kind) for row in sorted(rows, key=lambda row: row['number'])]
        return f'## {title}\n\n' + ('\n'.join(entries) if entries else 'None.')
    sections = [section('Resolved issues', issues, 'issues'), section('Merged pull requests', prs, 'pull')]
    if previous:
        sections.append(f'[Compare changes](https://github.com/{REPO}/compare/{previous}...{sha})')
    return '\n\n'.join(sections)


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
