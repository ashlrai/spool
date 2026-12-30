class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.59/spool-v0.1.59-aarch64-apple-darwin"
      sha256 "00a33a7f2491171bdb05ecd71c604f1e3a896cd0846d3fdc8c807fee6e6f7832"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.59/spool-v0.1.59-x86_64-apple-darwin"
      sha256 "8ef9af5402f8863dacdde761a78c8f7ccb5e4ff0acf3189e783e80d8c454a8b3"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.59/spool-v0.1.59-aarch64-unknown-linux-gnu"
      sha256 "2e876793f0949e9181f4d7af6de28c436f3840a9da666f8d9ab9a251748c57f6"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.59/spool-v0.1.59-x86_64-unknown-linux-gnu"
      sha256 "9c62949e52ae4e73acce2aba0eb74261d548896ddaaa640d531bf0a312e34a55"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
