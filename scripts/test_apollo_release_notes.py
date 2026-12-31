"""Offline tests for GitHub release attribution. No generated release notes fixture."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('notes', Path(__file__).with_name('apollo_release_notes.py'))
notes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(notes)


def when(day):
    return f'2026-01-{day:02d}T12:00:00Z'


def release(tag, day, preview=False, draft=False, apollo=True):
    version = tag.removeprefix('apollo-')[1:]
    names = ['SHA256SUMS'] + [f'apollo-{version}-{platform}.zip' for platform in
                              ('macos-aarch64', 'linux-aarch64', 'linux-x86_64')]
    return dict(tag_name=tag, published_at=when(day), prerelease=preview, draft=draft,
                assets=[{'name': name} for name in (names if apollo else ['SHA256SUMS', 'other-linux-x86_64'])])


def issue(number, day=4, reason='completed', milestone=None):
    return dict(number=number, title=f'issue {number}', state='closed', state_reason=reason,
                closed_at=when(day), milestone={'title':milestone} if milestone else None)


class NotesTest(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory(); self.addCleanup(tmp.cleanup)
        previous=os.getcwd(); os.chdir(tmp.name); self.addCleanup(os.chdir, previous)
        self.git('init','-q','-b','master'); self.git('config','user.name','fixture'); self.git('config','user.email','fixture@example.invalid')
        self.base=self.commit('base'); self.git('tag','v0.1.2'); self.a=self.commit('a'); self.git('tag','apollo-v0.1.3-preview.1')
        self.b=self.commit('b'); self.git('checkout','-qb','other',self.base); self.foreign=self.commit('other history'); self.git('tag','v0.1.9'); self.git('checkout','-q','master')
        self.releases=[release('v0.1.2',1),release('apollo-v0.1.3-preview.1',3,True), release('v99.0.0',4,apollo=False),release('v0.1.9',4)]
        self.prs=[self.pr(10,self.a,2), self.pr(11,self.b,4),self.pr(9,self.base,1),self.pr(16,self.foreign,3),self.pr(17,self.b,4,base='elsewhere')]
        self.issues=[issue(20),issue(21),issue(22,reason='not_planned'),issue(23,day=1),issue(24,day=6),issue(25,reason='duplicate'),issue(26,reason=None),dict(issue(27),state='open'), dict(issue(28),pull_request={}),issue(29),issue(30,day=1,milestone='apollo v0.2.0'),issue(31,day=1),issue(32,milestone='v0.1.3-preview.2')]
        self.milestones=[dict(title='v0.2.0',description="The first words.\r\n\r\n- Needs apollo-core 0.1.4.")]
        self.seen=[]

    def git(self,*args):
        return subprocess.check_output(['git',*args],text=True).strip()

    def commit(self,title):
        self.git('commit','--allow-empty','-qm',title); return self.git('rev-parse','HEAD')

    def pr(self,n,sha,day,base='master'):
        return dict(number=n,title=f'pr {n}',merged_at=when(day),base={'ref':base,'repo':{'full_name':notes.REPO}},merge_commit_sha=sha,body='Refs #20, #22, #23, #24, #25, #26, #27, #28.\nRefs other/repo#29')

    def collect(self,tag='v0.2.0',sha=None):
        def api(path):
            return {'releases':self.releases,'pulls':self.prs,'issues':self.issues,'milestones':self.milestones}[path.split('?')[0]]
        def closing(n):
            self.seen.append(n); return {21,31}
        return notes.generate(sha or self.b,tag,notes.timestamp(when(5)),api,closing)

    def test_stable_uses_published_stable_ancestor_and_exact_merged_prs(self):
        body=self.collect(); self.assertEqual(self.seen,[10,11]); self.assertIn('compare/v0.1.2...',body)
        for n in (20,21,30,31): self.assertIn(f'/issues/{n})',body)
        for n in (22,23,24,25,26,27,28,29,32): self.assertNotIn(f'/issues/{n})',body)

    def test_the_page_has_its_sections_in_this_order(self):
        body = self.collect()
        self.assertEqual([line for line in body.splitlines() if line.startswith('#')], [
            "## What's new", '## Downloads', '## Resolved issues', '## Changes since v0.1.2', '## Verification'])
        self.assertTrue(body.startswith("## What's new\n\nThe first words.\n\n- Needs apollo-core 0.1.4.\n\n## Downloads\n\n"))
        base = f'https://github.com/{notes.REPO}/releases/download/v0.2.0/'
        for name in ('macos-aarch64', 'linux-x86_64', 'linux-aarch64', 'windows-x86_64'):
            self.assertIn(f'[apollo-0.2.0-{name}.zip]({base}apollo-0.2.0-{name}.zip)', body)
        self.assertIn(f'[SHA256SUMS]({base}SHA256SUMS)', body)

    def test_an_empty_description_leaves_only_its_section_out(self):
        for description in (None, '', ' \n'):
            self.milestones[0]['description'] = description
            self.assertTrue(self.collect().startswith('## Downloads\n\n'))

    def test_a_missing_milestone_and_one_with_headings_stop_the_release(self):
        for milestones in ([], self.milestones * 2, [dict(title='v0.2.0', description='## Downloads')],
                           [dict(title='v0.2.0', description='Title\n---\ntext')],
                           [dict(title='v0.2.0', description='text\n\nTitle\n===')],
                           [dict(title='v0.2.0', description='<h2>Title</h2>')]):
            self.milestones = milestones
            with self.assertRaises(ValueError):
                self.collect()
        self.milestones = [dict(title='v0.2.0', description='text\n\n---\n\n### Part\n\n- one')]
        self.assertIn('### Part', self.collect())

    def test_every_commit_on_master_has_a_line_with_its_pull_request(self):
        sha = self.commit('feat: a [link](https://example.invalid) <x> @somebody (#12)')
        body = self.collect(sha=sha)
        changes = body.split('## Changes since v0.1.2\n\n')[1].split('\n\n')[0].splitlines()
        self.assertEqual(changes[1:], ['- b', '- a'])
        self.assertIn(f'([#12](https://github.com/{notes.REPO}/pull/12))', changes[0])
        self.assertIn(r'a \[link\]', changes[0]); self.assertNotIn('<x>', body); self.assertNotIn('@somebody', body)

    def test_a_title_makes_no_link_of_its_own(self):
        title = 'see https://example.invalid, www.example.invalid, @some-body, me@example.invalid, other/repo#7, GH-8, _www.example.invalid & C#'
        for line in (notes.change(title), notes.item(dict(number=1, title=title), 'issues')):
            for link in ('://', 'www.', '@some', '@example', '#7', 'GH-8'):
                self.assertNotIn(link, line.replace(f'https://github.com/{notes.REPO}', ''))
            self.assertIn('C#', line)
            self.assertEqual(line.replace('\u2060', '').split('see ')[1], title.split('see ')[1].replace('&', '&amp;').replace('_', r'\_'))

    def test_historical_and_new_stable_boundaries(self):
        for previous in ('apollo-v0.1.1', 'apollo-v0.1.3', 'v0.1.4'):
            with self.subTest(previous=previous):
                self.git('tag', previous, self.a)
                self.releases.append(release(previous, 3))
                self.seen.clear()
                body = self.collect()
                self.assertIn(f'compare/{previous}...', body)
                self.assertEqual(self.seen, [11])
                self.releases.pop()

    def test_plain_tag_marked_prerelease_does_not_hide_unshipped_prs(self):
        tag = 'v0.1.4'
        self.git('tag', tag, self.a)
        self.releases.append(release(tag, 3, preview=True))
        body = self.collect()
        self.assertIn('compare/v0.1.2...', body)
        self.assertEqual(self.seen, [10, 11])

    def test_ignores_foreign_assets_drafts_and_unpublished_tags_at_same_commit(self):
        for tag in ('v9.0.0', 'v9.0.1', 'v9.0.2', 'v9.0.3'):
            self.git('tag', tag, self.b)
        partial = release('v9.0.3', 4)
        partial['assets'].pop()
        self.releases += [release('v9.0.0', 4, apollo=False), release('v9.0.1', 4, draft=True), partial]
        self.assertIn('compare/v0.1.2...', self.collect())

    def test_rejects_noncanonical_current_tags(self):
        for tag in ('apollo-v0.1.3', 'v00.2.0', 'v0.2.0+build', 'v0.2.0-preview.1'):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                self.collect(tag)

    def test_same_sha_and_first_release_are_explicit(self):
        self.assertIn('## Changes since v0.1.2\n\nNone.',self.collect(sha=self.base)); self.assertEqual(self.seen,[])
        self.releases=[]; body=self.collect(); self.assertIn('## Changes\n\n- b\n- a\n- base\n\n## Verification',body); self.assertNotIn('Compare changes',body)

    def test_missing_tag_fails_instead_of_publishing_partial_notes(self):
        self.releases=[release('v0.1.7',2)]
        with self.assertRaises(subprocess.CalledProcessError): self.collect()

    def test_only_explicit_local_refs_are_accepted(self):
        self.assertEqual(notes.references('Refs #1, #2 and #3.\nPrior issue #4.\nFixes https://github.com/apollo-dev-tools/apollo-tui/issues/5\nRefs other/repo#6\nRefs apollo-dev-tools/apollo-tui#7'),{1,2,3,5,7})

    def test_real_publication_output_is_single_line_data_and_sha_mismatch_fails(self):
        import base64
        import json
        fields = {'GITHUB_REPOSITORY': notes.REPO, 'GITHUB_SHA': self.b,
                  'GITHUB_RUN_ID': '1', 'TAG': 'v0.1.3', 'VERSION': '0.1.3',
                  'GITHUB_EVENT_NAME': 'push', 'GITHUB_OUTPUT': 'step-output'}
        text = '## Changes\n\n- PR title: `$(example)`\nextra=value'
        run = {'head_sha': self.b, 'created_at': when(5)}
        with patch.dict(os.environ, fields), patch.object(notes, 'generate', return_value=text), patch.object(notes, 'output', return_value=json.dumps(run)):
            notes.main()
        lines = Path('step-output').read_text().splitlines()
        self.assertEqual(len(lines), 1)
        key, value = lines[0].split('=', 1)
        self.assertEqual(key, 'body_b64')
        self.assertEqual(base64.b64decode(value).decode(), text)
        with patch.dict(os.environ, fields), patch.object(notes, 'output', return_value=json.dumps(dict(run, head_sha=self.a))):
            with self.assertRaisesRegex(ValueError, 'SHA differs'):
                notes.main()

    def test_dry_run_checks_metadata_but_does_not_emit_body(self):
        with patch.dict(os.environ,{'GITHUB_REPOSITORY':notes.REPO,'GITHUB_SHA':self.b,'GITHUB_RUN_ID':'1','TAG':'','VERSION':'0.1.3-dryrun','GITHUB_EVENT_NAME':'workflow_dispatch','GITHUB_OUTPUT':'out'}), patch.object(notes,'generate',return_value='sample') as generator, patch.object(notes,'output',return_value='{"head_sha":"'+self.b+'","created_at":"'+when(5)+'"}'):
            notes.main(); self.assertFalse(Path('out').exists()); generator.assert_called_once_with(self.b,'v0.1.3',notes.timestamp(when(5)))


if __name__=='__main__':
    unittest.main()
