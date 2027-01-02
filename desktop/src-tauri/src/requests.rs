use crate::session::{Access, GrantSource};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Only omission can select another operation. An explicit null must not
// turn a malformed readback request into a publish request.
fn string_if_present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Factory {
    pub name: String,
    pub model: String,
    pub port: Option<u16>,
    pub peers: Vec<String>,
    pub track: Vec<String>,
    pub connect: Vec<String>,
    pub glm_model: String,
    #[serde(default)]
    pub devin_model: String,
    #[serde(default)]
    pub openai_model: String,
    #[serde(default)]
    pub anthropic_model: String,
    pub all_in: bool,
}

/// Where leftovers go, and how much of them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Yes {
    pub projects: Vec<String>,
    pub most: u8,
    pub open: u8,
    pub accounts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Maintenance {
    pub fleet: bool,
    pub tools: Vec<String>,
    pub integrations: bool,
    #[serde(default)]
    pub cleanup: bool,
    #[serde(default)]
    pub news: bool,
    #[serde(default)]
    pub news_readers: Vec<String>,
    #[serde(default)]
    pub keep_improve: bool,
    pub spool_cli: bool,
    pub spool_desktop: bool,
    pub source: bool,
    pub interval_hours: u16,
}

/// What a paired phone may do beyond watching, pausing and sending notes.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhonePolicy {
    pub start: bool,
    pub leaders: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeadFocus {
    pub id: String,
    pub pool_sha256: String,
    pub sha256: String,
    pub revision: u64,
}

/// The model a person chose for one message, in the words of its tool. The engine
/// takes only what it offers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub model: String,
    pub effort: Option<String>,
    #[serde(default)]
    pub fast: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub role: String,
    pub text: String,
    /// Whether it was made from what others wrote.
    #[serde(default)]
    pub quoted: bool,
}

/// The window names a page, never an address.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Page {
    Glm,
    Openai,
    Anthropic,
    OpenaiCredit,
    AnthropicCredit,
}

impl Page {
    pub fn url(self) -> &'static str {
        match self {
            Self::Glm => "https://z.ai/manage-apikey/apikey-list",
            Self::Openai => "https://platform.openai.com/api-keys",
            Self::Anthropic => "https://platform.claude.com/keys/api-keys",
            Self::OpenaiCredit => {
                "https://platform.openai.com/settings/organization/billing/credit-grants"
            }
            Self::AnthropicCredit => "https://platform.claude.com/spending/billing",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    Pause,
    Resume,
    Again,
    Checkpoint,
    Drain,
    Cancel,
    Retry,
    HandsStop,
    HandsResume,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Artifact {
    Patch,
    Contribution,
    ContributionPatch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaseFormat {
    Json,
    Patch,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeviceLink {
    Connected { host: String, agents: Vec<String> },
    Hosted { owner: String, platform: String },
    Share { owner: String, agents: Vec<String> },
}

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Bootstrap {},
    Choose {},
    Create {
        factory: Factory,
    },
    Practice {
        challenge: String,
    },
    Catalog {},
    Demo {
        challenge: String,
    },
    CheckCase {},
    SaveCheckedCase {
        case_sha256: String,
        format: CaseFormat,
    },
    Settings {
        access: Access,
    },
    /// Give a changed pool the access that the version before it had.
    Allow {},
    /// The factories of this computer. Only the bridge knows where one with this
    /// ID is.
    Factories {},
    OpenFactory {
        id: String,
    },
    NameFactory {
        id: String,
        name: String,
    },
    /// Say no more that this one works.
    DismissFactory {
        id: String,
    },
    Snapshot {
        refresh: bool,
        /// Leave out jobs that were over before this Unix time.
        #[serde(default)]
        since: u64,
    },
    /// Show where a provider hands out a key, or says what is left of a credit.
    OpenPage {
        page: Page,
    },
    /// Show the page of an offer that `spool offers` names.
    OpenOffer {
        name: String,
    },
    /// What a person read on the billing page of an organization, in dollars.
    Credit {
        window: String,
        left: f64,
        of: f64,
        ends: Option<String>,
        monthly: bool,
        next: Option<f64>,
        blocked_until: Option<String>,
        because: Option<String>,
    },
    /// Open the page of System Settings that says what Spool may read.
    PrivacySettings {},
    /// How large the window draws everything, in percent.
    TextSize {
        #[allow(dead_code)] // The desktop_test harness has no window.
        percent: u16,
    },
    /// Whether Spool shows in the menu bar. Without `on` it only asks.
    MenuBar {
        on: Option<bool>,
    },
    /// Whether the companion stands on the desktop. Without `on` it only asks.
    Companion {
        on: Option<bool>,
    },
    /// End, and open again where the page and the window stand now. `seen` says
    /// whether anything of the window was in sight.
    Restart {
        page: Value,
        #[allow(dead_code)] // The desktop_test harness has no window.
        seen: bool,
    },
    /// The page stands where it stood before a restart.
    Resumed {},
    /// Whether Spool keeps itself up to date on this computer. Without `on` a
    /// person is here now and wants what waits for that.
    UpdateItself {
        on: Option<bool>,
    },
    /// The sessions that this person has with agents outside Spool. With `on` it changes
    /// whether Spool looks for them, on this computer and for every factory.
    Outside {
        on: Option<bool>,
    },
    /// Lets the tool of such a session sum it up, for the leader.
    OutsideBrief {
        id: String,
    },
    Switch {
        worker: String,
        on: bool,
    },
    MayUse {
        accounts: Vec<String>,
        how: String,
    },
    /// Without a yes it ends.
    Leftovers {
        yes: Option<Yes>,
    },
    Analytics {
        days: u16,
    },
    Activity {
        minutes: u32,
    },
    TraceSummary {
        days: u16,
    },
    Phone {},
    PhoneAccess {
        policy: Option<PhonePolicy>,
    },
    PhonePair {},
    PhoneConnect {
        on: bool,
    },
    PhoneRevoke {
        id: String,
    },
    News {},
    NewsCheck {
        all: bool,
    },
    NewsRead {
        resources: Vec<String>,
    },
    NewsDismiss {
        id: String,
    },
    ChatApps {},
    ChatAdd {
        service: String,
        secret: String,
        person: Option<String>,
        servers: Option<(String, String)>,
    },
    ChatLink {
        service: String,
    },
    ChatRemove {
        service: String,
    },
    Keys {},
    KeyAdd {
        name: String,
        hosts: Vec<String>,
        open: bool,
        #[serde(default)]
        replace: bool,
        secret: String,
    },
    KeyImport {
        clean: bool,
    },
    KeyForget {
        name: String,
    },
    AccountAdd {
        name: String,
        owners: Vec<String>,
        email: String,
        // True asks for the file, false takes the key away, null changes nothing.
        ssh_key: Option<bool>,
    },
    AccountForget {
        name: String,
    },
    PeerSetup {
        pool_sha256: String,
        host: String,
        #[serde(default, deserialize_with = "string_if_present")]
        expect: Option<String>,
    },
    Bus {},
    BusDevice {
        pool_sha256: String,
        head: u64,
        link: DeviceLink,
    },
    SlackReplies {
        pool_sha256: String,
        id: String,
    },
    SlackReview {
        pool_sha256: String,
        id: String,
    },
    SlackConfirm {
        pool_sha256: String,
        id: String,
        expect: String,
        sender: String,
        #[serde(default, deserialize_with = "string_if_present")]
        timestamp: Option<String>,
    },
    BusRelay {
        pool_sha256: String,
        source: String,
        agent: String,
        expect: Option<String>,
    },
    Team {},
    TeamWait {
        pool_sha256: String,
        after: u64,
    },
    ProposalList {
        pool_sha256: String,
    },
    ChooseProposal {
        pool_sha256: String,
        id: String,
        agent: String,
    },
    ShareProposal {
        pool_sha256: String,
        id: String,
        agent: String,
        offer_sha256: String,
    },
    #[serde(rename = "proposalRequest")]
    ProposalPacket {
        pool_sha256: String,
        id: String,
        agent: String,
    },
    SaveProposalPacket {
        pool_sha256: String,
        id: String,
        agent: String,
        request_sha256: String,
    },
    ImportProposal {
        pool_sha256: String,
        id: String,
        agent: String,
        request_sha256: String,
    },
    ReviewProposal {
        pool_sha256: String,
        id: String,
    },
    VerifyProposal {
        pool_sha256: String,
        id: String,
        review_sha256: String,
    },
    ProposalPatch {
        pool_sha256: String,
        id: String,
        review_sha256: String,
    },
    SaveProposalPatch {
        pool_sha256: String,
        id: String,
        review_sha256: String,
    },
    CloseProposal {
        pool_sha256: String,
        id: String,
        close_sha256: String,
    },
    AddClient {
        pool_sha256: String,
        revision: u64,
        agent: String,
        provider: String,
    },
    ClientConfig {
        pool_sha256: String,
        agent: String,
        contribute: bool,
    },
    TeamInit {
        share_all: bool,
    },
    TeamSharing {
        share_all: bool,
        revision: u64,
    },
    TeamSync {},
    TeamRemember {
        id: String,
        text: String,
        expect: Option<String>,
        share_all: bool,
    },
    TeamForget {
        id: String,
        expect: String,
    },
    Note {
        id: String,
        text: String,
    },
    Notes {
        id: String,
    },
    /// All that was said with a persistent agent, by its name in the pool.
    Talk {
        name: String,
    },
    /// What the person writes to it. It goes out once, as it is.
    TalkWrite {
        name: String,
        text: String,
    },
    /// A button or words for what waits. Several entries are comma-separated.
    Answer {
        ids: String,
        answer: Option<String>,
        text: Option<String>,
    },
    /// Leave a kind of it to Spool, or take that back.
    Always {
        kind: String,
        on: bool,
    },
    /// See or choose when this person is told that something waits.
    Tell {
        about: Option<String>,
        quiet: Option<String>,
        app: Option<bool>,
    },
    Revise {
        id: String,
        new_id: String,
        text: String,
        #[serde(default)]
        notes: Vec<Value>,
    },
    TeamSend {
        id: String,
        to: String,
        text: String,
        reply_to: Option<String>,
    },
    TeamRead {
        id: String,
        kind: String,
    },
    TeamAck {
        id: String,
        /// Mail to the leader, which has no hands of its own to put it away.
        #[serde(default)]
        leader: bool,
    },
    TeamRespond {
        id: String,
    },
    TeamWork {
        pool_sha256: String,
        revision: u64,
        agents: Vec<String>,
        messages: Vec<String>,
    },
    AccessReport {
        refresh: bool,
    },
    PrepareConsole {
        model: String,
    },
    SignInConsole {},
    Topology {
        refresh: bool,
    },
    Integrations {
        refresh: bool,
    },
    Providers {
        refresh: bool,
        #[serde(default)]
        cloud: bool,
    },
    Offers {
        refresh: bool,
        #[serde(default)]
        open_usage: bool,
    },
    UsageAccess {
        pool_sha256: String,
        request: Option<String>,
    },
    GrokUsage {
        pool_sha256: String,
        binding_sha256: Option<String>,
        #[serde(default)]
        open_usage: bool,
    },
    GrokMonitor {
        pool_sha256: String,
        binding_sha256: Option<String>,
    },
    GrantUsage {
        source: GrantSource,
        pool_sha256: String,
        #[serde(default, deserialize_with = "string_if_present")]
        binding_sha256: Option<String>,
        #[serde(default)]
        open_usage: bool,
    },
    GrantMonitor {
        source: GrantSource,
        pool_sha256: String,
        // Only explicit null disables this source.
        #[serde(deserialize_with = "Option::<String>::deserialize")]
        binding_sha256: Option<String>,
    },
    // Only the native supervisor can request a background read.
    #[serde(skip)]
    #[allow(dead_code)] // The desktop_test harness has no supervisor.
    GrokDue {},
    #[serde(skip)]
    #[allow(dead_code)]
    GrantDue {
        source: GrantSource,
    },
    Compute {
        refresh: bool,
        /// How many cores checks and builds may use from now on. 0 is the usual share.
        #[serde(default)]
        cores: Option<u16>,
    },
    Storage {
        host: Option<String>,
        #[serde(default)]
        free: bool,
    },
    Models,
    Upkeep {
        refresh: bool,
    },
    Maintenance {
        policy: Option<Maintenance>,
    },
    Maintain {
        if_due: bool,
    },
    History {},
    Lead {
        id: String,
        message: String,
        history: Vec<Message>,
        resources: Vec<String>,
        pick: Option<Pick>,
        focus: Option<LeadFocus>,
        #[serde(default)]
        map: Option<String>,
    },
    ResumeLead {
        id: String,
    },
    LeadStep {
        id: String,
        n: u8,
        undo: bool,
    },
    Work {
        jobs: Option<u8>,
        seconds: u32,
        /// Start it again after each shift, until somebody stops it.
        #[serde(default)]
        keep: bool,
    },
    Control {
        action: Control,
        id: Option<String>,
    },
    Trace {
        run: String,
    },
    Describe {
        id: String,
    },
    Patch {
        id: String,
    },
    Save {
        id: String,
        kind: Artifact,
    },
    ChooseMission {},
    ChooseTeamMission {
        pool_sha256: String,
        revision: u64,
        message_id: String,
    },
    FirstMission {},
    Prepare {
        challenge: String,
        resources: Vec<String>,
        budget: u32,
    },
    Submit {
        draft: String,
        id: String,
        priority: u8,
    },
    Export {
        id: String,
    },
    Improve {},
    ImproveIdea {
        area: String,
        text: String,
    },
    ImproveHold {
        paused: bool,
    },
    ImproveDraft {
        aim: String,
    },
    ImproveStart {
        seconds: u64,
        #[serde(default)]
        keep: bool,
    },
}
