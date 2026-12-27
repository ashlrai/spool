class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.27/spool-v0.1.27-aarch64-apple-darwin"
      sha256 "75f0446a79136d4489bce0580600e45fe465a2d900e3104d8bf2e09fd76dedc3"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.27/spool-v0.1.27-x86_64-apple-darwin"
      sha256 "4aa753fab8675f4612821f60d21d7019f50d5caaf0e1f3585c832fd7991c3b0e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.27/spool-v0.1.27-aarch64-unknown-linux-gnu"
      sha256 "339828da1f041880be0e0cc14383ad3a9bcfcd49eb2dc780ef938af3635d3515"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.27/spool-v0.1.27-x86_64-unknown-linux-gnu"
      sha256 "5fae6f6fc2a8734d182c7f6f0ddca8fafcf50631a7c9a3199c7b9bdc8499aef0"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
