class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.23/spool-v0.1.23-aarch64-apple-darwin"
      sha256 "16642dc90957f8bd7251f8983cb121dcd73a69ade9452037d91926be0a9443a8"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.23/spool-v0.1.23-x86_64-apple-darwin"
      sha256 "e0a13f1e44a6e4d2a557fe0ced4d11da73ce98f80c1aa860e8562d9f68086cf5"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.23/spool-v0.1.23-aarch64-unknown-linux-gnu"
      sha256 "aa787b919d4b2e87c298c34281ce6f7c1bde856910373ceb75ec63e691ac4573"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.23/spool-v0.1.23-x86_64-unknown-linux-gnu"
      sha256 "b5eab73cd3fe48e06dff630ab34a20a7ddbca4d2510e33c0284220cf6cc528db"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
