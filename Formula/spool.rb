class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.54/spool-v0.1.54-aarch64-apple-darwin"
      sha256 "01f33340ae63c1bc494885a76f7ac5656e723389e746e8a2d49d559309e6edf8"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.54/spool-v0.1.54-x86_64-apple-darwin"
      sha256 "200b882b6aaa0ec59acf0b5ed7b5d0716da3e48088659a897c5f8b8ac3ef498e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.54/spool-v0.1.54-aarch64-unknown-linux-gnu"
      sha256 "49fffbf9a04594f880b0470f6aa641082f0c1acd48be21e6519c3cd084fec977"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.54/spool-v0.1.54-x86_64-unknown-linux-gnu"
      sha256 "6badb4ce5020277a1923b4e9b4c4d6bea060b45acbf714833c08616f7d09f3eb"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
