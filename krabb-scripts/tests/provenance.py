"""Every Krabb out there accepts only files signed by these workflows, from this branch."""

from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / '.github/workflows'
USES = re.compile(r'^\s*(?:- )?uses:\s*(\S+)(.*)$', re.MULTILINE)

# What a proof names as its signer. Changing one locks out every Krabb released before, which
# then refuses to update. See Provenance in krabb-handbook/release.md.
RELEASE = 'publish.yml'
INDEX = 'index.yml'
BRANCH = 'main'


def workflow(name):
    return (WORKFLOWS / name).read_text()


def callers(name):
    return {path.name for path in WORKFLOWS.glob('*.yml')
            if f'uses: ./.github/workflows/{name}' in path.read_text()}


class Provenance(unittest.TestCase):
    def test_only_the_release_and_the_index_workflow_sign(self):
        signers = {path.name for path in WORKFLOWS.glob('*.yml')
                   if 'uses: actions/attest@' in path.read_text()}

        self.assertEqual(signers, {RELEASE, INDEX})

        # A signer started by itself could sign from any branch or with any files.
        for name in signers:
            triggers = workflow(name).split('\non:\n')[1].split('\npermissions:\n')[0]

            self.assertEqual(re.findall(r'^  (\w+):', triggers, re.MULTILINE), ['workflow_call'])

    def test_both_are_reached_from_main_only(self):
        self.assertEqual(callers(RELEASE), {'release.yml'})
        self.assertEqual(callers(INDEX), {RELEASE, 'withdraw.yml', 'protocol.yml'})

        plan = (ROOT / 'krabb-scripts/plan.sh').read_text()

        self.assertIn(f'"$KRABB_REF" != refs/heads/{BRANCH} ]]', plan)
        self.assertIn(f'commits/{BRANCH}"', plan)
        self.assertIn("needs.plan.outputs.publish == 'true'", workflow('release.yml'))

        for name in ['withdraw.yml', 'protocol.yml']:
            self.assertIn(f"if: github.ref != 'refs/heads/{BRANCH}'", workflow(name))

    def test_the_proof_is_signed_before_and_published_with_the_files(self):
        release = workflow(RELEASE)

        steps = [release.index(text) for text in [
            'name: Attest The Release', 'subject-path: release/*', 'name: Attach The Proof',
            '"release/krabb-v$KRABB_VERSION.sigstore.json"', 'gh release create', '--draft=false',
        ]]

        self.assertEqual(steps, sorted(steps))

    def test_every_action_is_pinned_to_a_commit(self):
        for path in sorted(WORKFLOWS.glob('*.yml')):
            for name, comment in USES.findall(path.read_text()):
                if name.startswith('./'):
                    continue

                with self.subTest(workflow=path.name, action=name):
                    self.assertRegex(name, r'@[0-9a-f]{40}$')
                    self.assertRegex(comment, r'^ # \S+')


if __name__ == '__main__':
    unittest.main()
