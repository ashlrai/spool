class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.21/spool-v0.1.21-aarch64-apple-darwin"
      sha256 "373f08e932f8b0d5e5d2d189ae7641bee352c6b1dea561ce838f76a9586dcc90"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.21/spool-v0.1.21-x86_64-apple-darwin"
      sha256 "fa22da5e23e7daadd17ccd1301f644ff50036e9f743b4cb8b798381a93b3f64e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.21/spool-v0.1.21-aarch64-unknown-linux-gnu"
      sha256 "7dd1ebb1cdfac59cf6c1a6ec04c9cd6bc37d34020792f276b9b7b2c680a40cb7"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.21/spool-v0.1.21-x86_64-unknown-linux-gnu"
      sha256 "aa4745fcbdf7bfa596d00c44f609dc0375e886dba7df5f7a442d092bee821f46"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
