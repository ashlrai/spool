class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.43/spool-v0.1.43-aarch64-apple-darwin"
      sha256 "4063928d78609f290e62e5a8ed307a6dcd7c6c4d7783030dc1dc0368031f9aeb"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.43/spool-v0.1.43-x86_64-apple-darwin"
      sha256 "fa85d6a59e926859c6c884cddcb4d0b2366faf0c7abf4e5be5cc664b3b2008c1"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.43/spool-v0.1.43-aarch64-unknown-linux-gnu"
      sha256 "c45682e9fe0db627e1c28af5df258ba003b6436119330e58607d793f3113986d"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.43/spool-v0.1.43-x86_64-unknown-linux-gnu"
      sha256 "d291bf55c6363806ff570ec094d40e5067d0e1e496c3f905362fca1efab8ef61"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
