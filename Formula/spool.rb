class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.20/spool-v0.1.20-aarch64-apple-darwin"
      sha256 "14956b20eb30c2c005285ef302618f7e1bda7f9b01291d8dfc9595ba98e2eab8"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.20/spool-v0.1.20-x86_64-apple-darwin"
      sha256 "38fd4525cab7818ba2c3812de8a664a07e36206f23ffef5628cb70f32ecd6cf4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.20/spool-v0.1.20-aarch64-unknown-linux-gnu"
      sha256 "673c05268402c57fb5924a17e5e1ede5d9229c293ee1471a9098ec9eb7a7d4ac"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.20/spool-v0.1.20-x86_64-unknown-linux-gnu"
      sha256 "cf4deaa759f4365adfae1ddbd6fc68105568c02250b77ce2f8a432188f3b4ab6"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
