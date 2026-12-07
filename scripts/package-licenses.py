"""Collect notices for an ImageSort binary distribution."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", help="Cargo target triple of the packaged binary")
    parser.add_argument("output", type=Path, help="destination license directory")
    parser.add_argument("--offline", action="store_true", help="use cached crate sources")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    manifest = root / "Source" / "Cargo.toml"
    offline = ["--offline"] if args.offline else []

    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked", *offline,
        "--manifest-path", str(manifest), "--filter-platform", args.target,
    ], cwd=root))
    packages = {package["name"]: package for package in metadata["packages"]}
    jpeg = Path(packages["turbojpeg-sys"]["manifest_path"]).parent / "libjpeg-turbo"
    fonts = Path(packages["epaint_default_fonts"]["manifest_path"]).parent / "fonts"
    libm = Path(packages["libm"]["manifest_path"]).parent

    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        "cargo", "about", "generate", "--locked", "--fail", *offline,
        "--manifest-path", str(manifest), "--target", args.target,
        "--output-file", str(output / "Dependencies.html"), str(manifest.with_name("about.hbs")),
    ], cwd=root, check=True)

    notices = {
        "ImageSort-LICENSE.txt": root / "LICENSE",
        "Third-party.txt": root / "Source" / "assets" / "third-party.txt",
        "Upstream-notices.txt": root / "Source" / "assets" / "upstream-notices.txt",
        "Rawler-LICENSE.txt": root / "Source" / "vendor" / "rawler" / "LICENSE",
        "Rawler-IMAGESORT.md": root / "Source" / "vendor" / "rawler" / "IMAGESORT.md",
        "Inter-OFL.txt": root / "Source" / "assets" / "inter" / "LICENSE.txt",
        "libjpeg-turbo-LICENSE.md": jpeg / "LICENSE.md",
        "libjpeg-turbo-README.ijg.txt": jpeg / "README.ijg",
        "libm-LICENSE.txt": libm / "LICENSE.txt",
        "egui-Hack.txt": fonts / "Hack-Regular.txt",
        "egui-Emoji-Icon-Font.txt": fonts / "emoji-icon-font-mit-license.txt",
        "egui-Noto-Emoji-OFL.txt": fonts / "OFL.txt",
        "egui-Ubuntu-UFL.txt": fonts / "UFL.txt",
    }
    for name, path in notices.items():
        shutil.copyfile(path, output / name)


if __name__ == "__main__":
    main()
