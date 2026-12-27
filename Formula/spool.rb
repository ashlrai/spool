class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.28/spool-v0.1.28-aarch64-apple-darwin"
      sha256 "9c1379ce690e3c55a18660dc0d83d086bdd35077b3c4d7c3251070aedf3cfc38"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.28/spool-v0.1.28-x86_64-apple-darwin"
      sha256 "968e236d7c020972146af98202967119032f9a214d1e5a7fbbf84ebf86905a83"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.28/spool-v0.1.28-aarch64-unknown-linux-gnu"
      sha256 "9908d277bd1ec87dc500bb58f98f9d1b4a0561fe67f38e2cceb81d2c4939fc2c"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.28/spool-v0.1.28-x86_64-unknown-linux-gnu"
      sha256 "3f0e331fb13d67a7233e7c1e9b23662241aac1bf36fd41bf2570d2b4199b80ca"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
