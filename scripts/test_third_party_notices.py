import tempfile
import unittest
from pathlib import Path

import scripts.third_party_notices as notices


class ThirdPartyNoticesTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for _, path in notices.PARTS:
            self.write(path, f'text of {path}')

    def write(self, path, text):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')

    def crate(self, name, source='registry+x', license='MIT', **files):
        for file, text in files.items():
            self.write(f'{name}/{file}', text)
        manifest = self.root / name / 'Cargo.toml'
        self.write(f'{name}/Cargo.toml', '')
        return {'name': name, 'version': '1.0.0', 'license': license, 'source': source, 'manifest_path': str(manifest)}

    def test_the_tree_leaves_out_what_only_a_macro_needs(self):
        tree = ('0apollo v1.0.0 (/w)\n1derive v1.0.0 (proc-macro)\n2syn v2.0.0\n3quote v1.0.0\n'
                '1serde v1.0.0\n2core v1.0.0+wasm\n1late v3.0.0 (https://x?rev=1#1)\n')
        self.assertEqual({name for name, _ in notices.built_in(tree)}, {'apollo', 'derive', 'serde', 'core', 'late'})

    def test_every_text_is_there_once(self):
        crates = [self.crate('two', LICENSE='same  \n', NOTICE='by two'), self.crate('one', LICENSE='same')]
        text = notices.notices(crates, self.root)
        self.assertEqual(text.count('\nsame\n'), 1)
        self.assertIn('==== one 1.0.0 (MIT)\n\n--- LICENSE\n\nsame\n', text)
        self.assertIn('==== two 1.0.0 (MIT)\n\n--- LICENSE: the same text as "one 1.0.0 (MIT)", LICENSE\n', text)
        self.assertIn('--- NOTICE\n\nby two\n', text)

    def test_a_crate_without_a_text_needs_one_that_fits_its_license(self):
        crate = self.crate('bare')
        with self.assertRaisesRegex(notices.Problem, 'bare 1.0.0 .* has no license text'):
            notices.notices([crate], self.root)
        self.write('packaging/notices/crates/bare.txt', 'License: MIT\nits text\n')
        self.assertIn('==== bare 1.0.0 (MIT)\n\n--- license\n\nits text\n', notices.notices([crate], self.root))
        with self.assertRaisesRegex(notices.Problem, 'under GPL-3.0 now'):
            notices.notices([{**crate, 'license': 'GPL-3.0'}], self.root)

    def test_a_crate_of_a_repository_has_its_license(self):
        self.write('repo/.git', '')
        self.write('repo/LICENSE', 'of all')
        crate = self.crate('repo/crates/one', source='git+https://x', NOTICE='of one')
        self.assertEqual(notices.texts_of(crate, self.root), [('LICENSE', 'of all'), ('NOTICE', 'of one')])

    def test_the_texts_fit_the_versions_of_this_repository(self):
        notices.check_versions(notices.ROOT)
        self.assertTrue((notices.ROOT / 'packaging/notices/rust.txt').read_text(encoding='utf-8')
                        .startswith(f'Rust {notices.RUST} '))


if __name__ == '__main__':
    unittest.main()
