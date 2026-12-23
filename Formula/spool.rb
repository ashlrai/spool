class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.12/spool-v0.1.12-aarch64-apple-darwin"
      sha256 "3ec112c7186e74e7104377d5604270f3f006c4f9df372d254b0d951db66f6de6"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.12/spool-v0.1.12-x86_64-apple-darwin"
      sha256 "3cef2e3eae27496ec6c501133ac2dcea8d31b7f41e28748233686410257812e4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.12/spool-v0.1.12-aarch64-unknown-linux-gnu"
      sha256 "26c81e56a9dac4c0965b17b4ebc6e03a7f136c6a7116cf0fca76f37f7a3bb3d6"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.12/spool-v0.1.12-x86_64-unknown-linux-gnu"
      sha256 "c615e116d32220ae74fde44a8fd049f7e3dbfee6008733ac71fdb6e5a7f38d47"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
