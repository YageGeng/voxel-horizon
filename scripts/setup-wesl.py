"""Expose the locked Bevy shaders to wgsl-analyzer without copying shader sources."""

import json
import subprocess
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory

# Published manifests reference Bevy's monorepo. Keep the shader imports we use
# and omit the reverse core_pipeline -> pbr edge that creates an analyzer cycle.
IMPORTS = {
    "constants": (),
    "bevy_render": (),
    "bevy_core_pipeline": ("bevy_render", "constants"),
    "bevy_pbr": ("bevy_render", "bevy_core_pipeline", "constants"),
}


def shader_packages(metadata: dict) -> dict[str, Path]:
    """Follow Cargo package IDs from the workspace through Bevy's facade."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n["deps"] for n in metadata["resolve"]["nodes"]}

    def dependency(parents, name):
        """Reject ambiguous versions instead of depending on Cargo's output order."""
        ids = {
            edge["pkg"]
            for parent in parents
            for edge in nodes[parent]
            if packages[edge["pkg"]]["name"] == name
        }
        if len(ids) != 1:
            raise ValueError(f"Expected one {name} dependency, found {sorted(ids)}")
        return ids.pop()

    bevy = dependency(metadata["workspace_members"], "bevy")
    engine = dependency([bevy], "bevy_internal")
    root = Path(packages[bevy]["manifest_path"]).parent
    sources = {}
    for name in IMPORTS:
        if name == "constants":
            sources[name] = root / "constants/shaders"
            continue
        package = packages[dependency([engine], name)]
        sources[name] = Path(package["manifest_path"]).parent / "src"
    return sources


def configure(workspace: Path, metadata: dict) -> int:
    """Validate all inputs and destinations before publishing any changes."""
    output = workspace / "target/wesl"
    changes = {}
    for name, source in shader_packages(metadata).items():
        source = source.resolve(strict=True)
        if not source.is_dir():
            raise NotADirectoryError(source)
        package = output / name
        link = package / "shaders"
        manifest = package / "wesl.toml"
        if package.is_symlink() or (package.exists() and not package.is_dir()):
            raise FileExistsError(f"Expected a package directory at {package}")
        if link.exists() and not link.is_symlink():
            raise FileExistsError(f"Expected a generated symlink at {link}")
        if manifest.is_symlink() or (manifest.exists() and not manifest.is_file()):
            raise FileExistsError(f"Expected a generated manifest at {manifest}")

        old_source = link.readlink() if link.is_symlink() else None
        if old_source != source:
            changes[link] = (old_source, source)
        text = 'edition = "2026_pre"\nroot = "shaders"\n\n[dependencies]\n'
        text += "".join(f'{dep} = {{ path = "../{dep}" }}\n' for dep in IMPORTS[name])
        content = text.encode()
        old_content = manifest.read_bytes() if manifest.exists() else None
        if old_content != content:
            changes[manifest] = (old_content, content)

    if changes:
        publish(output, changes)
    return len(changes)


def publish(output: Path, changes: dict) -> None:
    """Replace each entry atomically and restore earlier entries on an I/O failure."""
    output.mkdir(parents=True, exist_ok=True)
    # Stage on the same filesystem so rename never exposes a missing or partial file.
    with TemporaryDirectory(dir=output) as staging, ExitStack() as rollback:
        for index, (path, (old, new)) in enumerate(changes.items()):
            path.parent.mkdir(exist_ok=True)
            backup = Path(staging) / f"{index}.old"
            pending = Path(staging) / f"{index}.new"
            for entry, value in ((backup, old), (pending, new)):
                if isinstance(value, Path):
                    entry.symlink_to(value, target_is_directory=True)
                elif value is not None:
                    entry.write_bytes(value)
            pending.replace(path)
            if old is None:
                rollback.callback(path.unlink)
            else:
                rollback.callback(backup.replace, path)
        rollback.pop_all()


def main() -> None:
    """Read the locked workspace graph and report actionable setup failures."""
    workspace = Path(__file__).resolve().parents[1]
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    try:
        metadata = json.loads(subprocess.check_output(command, cwd=workspace))
        count = configure(workspace, metadata)
        print(f"WESL packages ready in {workspace / 'target/wesl'} ({count} changes)")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"WESL setup failed: {error}") from error


if __name__ == "__main__":
    main()
