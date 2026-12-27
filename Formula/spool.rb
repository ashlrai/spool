class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.31/spool-v0.1.31-aarch64-apple-darwin"
      sha256 "4c657dbec61d9aa61f055a2a1a84a258751b8ac5b337919f51a902f46d157dd1"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.31/spool-v0.1.31-x86_64-apple-darwin"
      sha256 "b6335e248ca5072b91fc98f353d9f7f441d98d826857f0b4a6e7ef328cfee11a"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.31/spool-v0.1.31-aarch64-unknown-linux-gnu"
      sha256 "ed77481c79f71e490919501b71e7592d6cb2e31940dd4125a96913e3faadf374"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.31/spool-v0.1.31-x86_64-unknown-linux-gnu"
      sha256 "cced8a6f60f9d35c3d65238ac3b70a10a06d9bfb764adfa5d2e060f53f516519"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
