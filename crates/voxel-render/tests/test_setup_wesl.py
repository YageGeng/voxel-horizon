"""Run with python3 crates/voxel-render/tests/test_setup_wesl.py."""

import runpy
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[3] / "scripts/setup-wesl.py"


class SetupWeslTests(unittest.TestCase):
    """Exercise Cargo resolution and publication without changing the real registry."""

    def setUp(self):
        """Give each test its own workspace and generated package tree."""
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.output = self.root / "target/wesl"
        self.local_shaders = self.root / "crates/voxel-render/src"
        self.local_shaders.mkdir(parents=True)
        self.configure = runpy.run_path(str(SCRIPT))["configure"]

    def metadata(self, version):
        """Model the relevant Cargo edges with opaque package IDs."""
        graph = {
            "game": ["bevy"],
            "bevy": ["bevy_internal"],
            "bevy_internal": ["bevy_render", "bevy_core_pipeline", "bevy_pbr", "bevy_ui_render"],
            "bevy_render": [],
            "bevy_core_pipeline": [],
            "bevy_pbr": [],
            "bevy_ui_render": [],
        }
        packages, nodes = [], []
        for name, deps in graph.items():
            crate = self.root / version / name
            source = crate / ("constants/shaders" if name == "bevy" else "src")
            source.mkdir(parents=True)
            packages.append(
                {"name": name, "id": version + name, "manifest_path": str(crate / "Cargo.toml")}
            )
            nodes.append({"id": version + name, "deps": [{"pkg": version + dep} for dep in deps]})
        return {"workspace_members": [version + "game"], "packages": packages, "resolve": {"nodes": nodes}}

    def test_follows_package_ids_and_skips_unchanged_files(self):
        """An unrelated version must not override the workspace's actual dependency."""
        data = self.metadata("active")
        other = self.metadata("other")
        data["packages"].extend(other["packages"])
        data["resolve"]["nodes"].extend(other["resolve"]["nodes"])
        self.configure(self.root, data)
        link = self.output / "bevy_render/shaders"
        self.assertEqual(link.resolve(), self.root / "active/bevy_render/src")
        manifest = self.output / "bevy_pbr/wesl.toml"
        self.assertIn("../bevy_render", manifest.read_text())
        with patch.object(Path, "replace", side_effect=AssertionError("unexpected rewrite")):
            self.configure(self.root, data)

    def test_generates_workspace_and_local_library_manifests(self):
        """A clean checkout and a stale root manifest both resolve to the generated library."""
        data = self.metadata("active")
        manifest = self.root / "wesl.toml"
        self.configure(self.root, data)
        expected = manifest.read_bytes()
        self.assertEqual(expected, (SCRIPT.parents[1] / "wesl.toml").read_bytes())
        project = tomllib.loads(expected.decode())
        self.assertEqual(project["root"], "assets/shaders")
        for dependency in project["dependencies"].values():
            self.assertTrue((self.root / dependency["path"] / "wesl.toml").is_file())
        library = self.root / project["dependencies"]["voxel_render"]["path"]
        config = tomllib.loads((library / "wesl.toml").read_text())
        self.assertEqual((library / config["root"]).resolve(), self.local_shaders)
        self.assertIn("bevy_render", config["dependencies"])
        manifest.write_text("stale")
        self.assertEqual(self.configure(self.root, data), 1)
        self.assertEqual(manifest.read_bytes(), expected)

    def test_ambiguous_workspace_dependencies_are_rejected(self):
        """Two directly used Bevy versions need an explicit choice."""
        data = self.metadata("first")
        other = self.metadata("second")
        data["packages"].extend(other["packages"])
        data["resolve"]["nodes"].extend(other["resolve"]["nodes"])
        data["workspace_members"].extend(other["workspace_members"])
        with self.assertRaisesRegex(ValueError, "Expected one bevy dependency"):
            self.configure(self.root, data)
        self.assertFalse(self.output.exists())

    def test_invalid_upgrade_preserves_all_links(self):
        """A missing final dependency must leave earlier packages untouched."""
        self.configure(self.root, self.metadata("old"))
        data = self.metadata("new")
        (self.root / "new/bevy_pbr/src").rmdir()
        with self.assertRaises(OSError):
            self.configure(self.root, data)
        self.assertEqual(len(list(self.output.glob("*/shaders"))), 6)
        for link in self.output.glob("*/shaders"):
            self.assertTrue(link.resolve() == self.local_shaders or link.resolve().is_relative_to(self.root / "old"))

    def test_failed_replacement_rolls_back_and_can_retry(self):
        """Simulate an I/O error after a successful link replacement."""
        self.configure(self.root, self.metadata("old"))
        data = self.metadata("new")
        replace = Path.replace
        calls = 0

        def fail_second(source, destination):
            """Allow rollback operations after the injected failure."""
            nonlocal calls
            calls += 1
            if calls == 2:
                raise OSError("injected failure")
            return replace(source, destination)

        with patch.object(Path, "replace", fail_second), self.assertRaisesRegex(OSError, "injected"):
            self.configure(self.root, data)
        self.assertEqual(len(list(self.output.glob("*/shaders"))), 6)
        for link in self.output.glob("*/shaders"):
            self.assertTrue(link.resolve() == self.local_shaders or link.resolve().is_relative_to(self.root / "old"))
        self.configure(self.root, data)
        self.assertEqual(len(list(self.output.glob("*/shaders"))), 6)
        for link in self.output.glob("*/shaders"):
            self.assertTrue(link.resolve() == self.local_shaders or link.resolve().is_relative_to(self.root / "new"))

    def test_existing_directory_is_preserved(self):
        """A conflicting output directory must never be removed or overwritten."""
        conflict = self.output / "bevy_pbr/shaders"
        conflict.mkdir(parents=True)
        with self.assertRaises(FileExistsError):
            self.configure(self.root, self.metadata("active"))
        self.assertTrue(conflict.is_dir())
        self.assertFalse((self.output / "constants/shaders").exists())


if __name__ == "__main__":
    unittest.main()
