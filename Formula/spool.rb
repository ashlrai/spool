class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.33/spool-v0.1.33-aarch64-apple-darwin"
      sha256 "1597261ae57ed14aa8f5da7e3f001483959c9d6f274cba911045730bddcc314b"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.33/spool-v0.1.33-x86_64-apple-darwin"
      sha256 "dd0aa7d907391f9d0f9cfa1a1d9f339c5b5a66232d05af45c72158f71000703a"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.33/spool-v0.1.33-aarch64-unknown-linux-gnu"
      sha256 "fc97ea2916433f4455fced27726341920c78f48b24aa508eb7eee271f1bdaeb3"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.33/spool-v0.1.33-x86_64-unknown-linux-gnu"
      sha256 "5076d1760065404dabe1613fc053831b66200a2769224aafa53c34b9d06f12bf"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
