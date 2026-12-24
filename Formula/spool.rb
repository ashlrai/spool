class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.19/spool-v0.1.19-aarch64-apple-darwin"
      sha256 "ee660a0b3f9819a7cdc32c5d33ac2601d09374589f124b4c7620939eda3857e1"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.19/spool-v0.1.19-x86_64-apple-darwin"
      sha256 "a1ad08ec17fcec91904d2ac9e22c2140b9e94e33fbc1359ca5b81af45600b92e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.19/spool-v0.1.19-aarch64-unknown-linux-gnu"
      sha256 "360bd5fbc9be5836638d92613369365e443ee521e28fe8773c3629bb6a1667f0"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.19/spool-v0.1.19-x86_64-unknown-linux-gnu"
      sha256 "0394e0c1446aa26048a5fb96250d3dcbde23bb8b6cd359fe731ed5a0b59d46c8"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
