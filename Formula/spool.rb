class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.42/spool-v0.1.42-aarch64-apple-darwin"
      sha256 "65d3e9b86653862ed0f861a561e00d81cc305fbea15d34db4098653cea73e8a9"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.42/spool-v0.1.42-x86_64-apple-darwin"
      sha256 "eb5ab3c9aa3f16b876d6ff38ca8d400efaaa3c341e1b19420840b9da8945e709"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.42/spool-v0.1.42-aarch64-unknown-linux-gnu"
      sha256 "4fa4cf74763d5476d39cb414a1e409c274c5aa90f16e7036ef0ed2fa10fee0f0"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.42/spool-v0.1.42-x86_64-unknown-linux-gnu"
      sha256 "b2876eb88254f2bb4dc6a0347ad69c6fdd8c36a1c406e878b6bbfb33e71ba370"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
