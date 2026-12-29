class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.48/spool-v0.1.48-aarch64-apple-darwin"
      sha256 "41452a9b770e0c24d459fbec03efc0987ddb310a746d4920cec6d94370578c70"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.48/spool-v0.1.48-x86_64-apple-darwin"
      sha256 "b4af6d855d8d2302d3f2ea03760feb1accd1d2d7edc939c4380d52094deca332"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.48/spool-v0.1.48-aarch64-unknown-linux-gnu"
      sha256 "ce5b0e14db3c2cbcda74926a62e9aa48b60110e10af79e35d6c6a16c766b8186"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.48/spool-v0.1.48-x86_64-unknown-linux-gnu"
      sha256 "3fb0279244378a163a3490aa931de98f6c734f90a334712062ba85450b87f822"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
