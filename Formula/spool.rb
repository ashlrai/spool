class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.41/spool-v0.1.41-aarch64-apple-darwin"
      sha256 "55ef0c4a2148c662aa760137d2b290b4887bd01f5e9f91896944d4abb706b320"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.41/spool-v0.1.41-x86_64-apple-darwin"
      sha256 "edc2bd297bb497c1b7a82af6d3196e7eee7faf4bec2538b5467d14749b5c48ac"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.41/spool-v0.1.41-aarch64-unknown-linux-gnu"
      sha256 "1e5cc69d26a3b128df10ea26686e37aaa31b685649e3dd906c109a8a19eb894d"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.41/spool-v0.1.41-x86_64-unknown-linux-gnu"
      sha256 "bd7d104c73a64c3b02bce0c0f7bf59cc076778b9583354051324561eaf40d142"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
