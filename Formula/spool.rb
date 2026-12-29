class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.45/spool-v0.1.45-aarch64-apple-darwin"
      sha256 "ca6491937b018c2894883603e4f2e222b2849323a2d2a728b7a35c9f4d639c75"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.45/spool-v0.1.45-x86_64-apple-darwin"
      sha256 "3e91f860ed2a2365f3d1965687d883c0d151aa7c33a45bcbebaaa5864b0d138e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.45/spool-v0.1.45-aarch64-unknown-linux-gnu"
      sha256 "92733e3ba35c59360376e47ed20617d583e3fab89edeaba6affca623120839a7"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.45/spool-v0.1.45-x86_64-unknown-linux-gnu"
      sha256 "3a31f6e7c00ba227673f23ea30c21d6ed13aa540a3ff17e080c0d7fc94bf0582"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
