"""Checks the direction of the IPC that carries an extension's network grants.

A renderer is untrusted. The browser process pushes an extension's granted hosts to the processes that host it, so the
message that carries them may exist only in the browser-to-renderer interfaces (`*Server.ipc`), and it must not be
routed on from a page. A message of that name in a renderer-to-browser interface (`*Client.ipc`) would let a compromised
renderer ask for the grant.
"""

import re
import unittest
from pathlib import Path

PATCH = Path(__file__).resolve().parents[2] / "bridge" / "patches" / "extension-ipc.patch"
MESSAGE = re.compile(r"^\+\s*(\[[^\]]*\]\s*)?(elaris_\w*host_access\w*)\(", re.MULTILINE)


def interfaces():
    """The added lines of the patch, by the interface file they were added to."""
    sections = {}
    current = None
    for line in PATCH.read_text().splitlines():
        if line.startswith("+++ b/"):
            current = line[len("+++ b/"):]
            # A patch may change one file in several sections.
            sections.setdefault(current, [])
        elif current and line.startswith("+"):
            sections[current].append(line)
    return {name: "\n".join(lines) for name, lines in sections.items()}


class ExtensionHostAccessIpc(unittest.TestCase):
    def test_a_renderer_has_no_message_that_asks_for_a_grant(self):
        for name, added in interfaces().items():
            if name.endswith("Client.ipc"):
                self.assertIsNone(MESSAGE.search(added), f"{name} lets a renderer send a host-access message")

    def test_the_browser_to_renderer_message_is_not_routed_from_a_page(self):
        found = []
        for name, added in interfaces().items():
            for match in MESSAGE.finditer(added):
                found.append(name)
                self.assertTrue(name.endswith("Server.ipc"), name)
                self.assertIn("NotRouted", match.group(1) or "", f"{match.group(2)} in {name} is routable")
        self.assertTrue(found, "the host-access message is not in the patch at all")


if __name__ == "__main__":
    unittest.main()
