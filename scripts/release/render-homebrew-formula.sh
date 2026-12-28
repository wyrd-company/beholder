#!/usr/bin/env bash

set -euo pipefail

if [[ $# -eq 3 ]]; then
  version="${1:?version is required}"
  release="$version"
  artifact_directory="${2:?artifact directory is required}"
  output="${3:?output path is required}"
elif [[ $# -eq 4 ]]; then
  version="${1:?version is required}"
  release="${2:?release tag is required}"
  artifact_directory="${3:?artifact directory is required}"
  output="${4:?output path is required}"
else
  echo "Usage: $0 <version> [release-tag] <artifact-directory> <output-path>" >&2
  exit 2
fi

repository="wyrd-company/beholder"

linux_x86_64_archive="$artifact_directory/beholder-linux-x86_64.tar.gz"
linux_arm64_archive="$artifact_directory/beholder-linux-arm64.tar.gz"
macos_arm64_archive="$artifact_directory/beholder-macos-arm64.tar.gz"

for archive in "$linux_x86_64_archive" "$linux_arm64_archive" "$macos_arm64_archive"; do
  if [[ ! -f "$archive" ]]; then
    echo "Missing expected Homebrew release asset: $archive" >&2
    exit 1
  fi
done

linux_x86_64_sha256="$(sha256sum "$linux_x86_64_archive" | cut -d' ' -f1)"
linux_arm64_sha256="$(sha256sum "$linux_arm64_archive" | cut -d' ' -f1)"
macos_arm64_sha256="$(sha256sum "$macos_arm64_archive" | cut -d' ' -f1)"

# Homebrew reads the version from these URLs only when the tag is the version
# and is dot-separated numbers, and `brew audit` rejects a version line that
# repeats it. From any other tag, such as 1.2.3-rc.1, it reads part of the file
# name, so the line names the version.
version_line="
  version \"$version\""
if [[ "$release" == "$version" && "$version" =~ ^[0-9]+(\.[0-9]+)*$ ]]; then
  version_line=""
fi

cat > "$output" <<FORMULA
class Beholder < Formula
  desc "Structural code index: symbols, complexity, and change-scoped risk"
  homepage "https://github.com/$repository"
  url "https://github.com/$repository/releases/download/$release/beholder-macos-arm64.tar.gz"$version_line
  sha256 "$macos_arm64_sha256"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm
  end

  on_linux do
    on_arm do
      url "https://github.com/$repository/releases/download/$release/beholder-linux-arm64.tar.gz"
      sha256 "$linux_arm64_sha256"
    end

    on_intel do
      url "https://github.com/$repository/releases/download/$release/beholder-linux-x86_64.tar.gz"
      sha256 "$linux_x86_64_sha256"
    end
  end

  def install
    bin.install "beholder"
    prefix.install_metafiles
  end

  test do
    assert_match "structural code index", shell_output("#{bin}/beholder --help")
  end
end
FORMULA
