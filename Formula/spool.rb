class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.30/spool-v0.1.30-aarch64-apple-darwin"
      sha256 "c8f0dd55cf8ae0e2b4246a60f941f94a2545015aa91b9ea05825ebec225708a4"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.30/spool-v0.1.30-x86_64-apple-darwin"
      sha256 "54c554867e6b38109c3984d05ed90a6a3cd14d6a7238115671940739180f7cf0"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.30/spool-v0.1.30-aarch64-unknown-linux-gnu"
      sha256 "a2e03ae7ce2fd7441cb5cf4b9f4eb68c5ad1d275a5429e0c37f30fc6f236c6e3"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.30/spool-v0.1.30-x86_64-unknown-linux-gnu"
      sha256 "a4be5c4e57c0e334038f09d75dac9bff96ed418c2a7b8148a8884497a913e845"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
