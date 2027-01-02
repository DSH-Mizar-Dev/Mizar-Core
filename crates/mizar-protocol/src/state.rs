//! Session runtime states.
//!
//! The table matches `protocol/states.json` (version 2), including codes 12–15.
//! A code this build does not know is not a [`SessionState`]; the frame decoder
//! rejects it. Callers that only need a label use [`SessionState::from_code`].

/// How loudly a state should read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Active,
    Waiting,
    Success,
    Failure,
    Alert,
}

/// How a state travels on the state channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateKind {
    /// True until replaced. The host heartbeats it.
    Held,
    /// An interval that also carries streaming body text.
    Stream,
    /// A one-shot ending. No heartbeat.
    Terminal,
}

/// What a session is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle = 0,
    Thinking = 1,
    Tool = 2,
    AwaitingApproval = 3,
    AwaitingUser = 4,
    StreamNarration = 5,
    StreamFinal = 6,
    Subagent = 7,
    Background = 8,
    Failed = 9,
    Editing = 10,
    Completed = 11,
    Paused = 12,
    Compacting = 13,
    Retrying = 14,
    Queued = 15,
}

struct Info {
    zh: &'static str,
    en: &'static str,
    detail: &'static str,
    tone: Tone,
    kind: StateKind,
    text: bool,
}

impl SessionState {
    /// Wire code. Unknown is never produced by this enum.
    pub fn code(self) -> u8 {
        self as u8
    }

    /// Decode a wire code. `None` is a code this build does not know.
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Idle,
            1 => Self::Thinking,
            2 => Self::Tool,
            3 => Self::AwaitingApproval,
            4 => Self::AwaitingUser,
            5 => Self::StreamNarration,
            6 => Self::StreamFinal,
            7 => Self::Subagent,
            8 => Self::Background,
            9 => Self::Failed,
            10 => Self::Editing,
            11 => Self::Completed,
            12 => Self::Paused,
            13 => Self::Compacting,
            14 => Self::Retrying,
            15 => Self::Queued,
            _ => return None,
        })
    }

    /// Every known code, in wire order.
    pub fn all() -> &'static [Self] {
        &ALL
    }

    fn info(self) -> Info {
        match self {
            Self::Idle => Info {
                zh: "空闲",
                en: "Idle",
                detail: "会话已就绪，没有任务在跑。",
                tone: Tone::Neutral,
                kind: StateKind::Held,
                text: false,
            },
            Self::Thinking => Info {
                zh: "思考推理中",
                en: "Thinking",
                detail: "模型正在推理，还没有正文输出。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::Tool => Info {
                zh: "调用工具中",
                en: "Running tool",
                detail: "正在执行一个工具调用。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::AwaitingApproval => Info {
                zh: "等待授权",
                en: "Awaiting approval",
                detail: "某个操作需要你批准才能继续。",
                tone: Tone::Waiting,
                kind: StateKind::Held,
                text: false,
            },
            Self::AwaitingUser => Info {
                zh: "等待你的回答",
                en: "Awaiting your answer",
                detail: "模型停下来问了你一个问题。",
                tone: Tone::Waiting,
                kind: StateKind::Held,
                text: false,
            },
            Self::StreamNarration => Info {
                zh: "中间态正文输出中",
                en: "Writing narration",
                detail: "模型正在输出过程正文，还会继续干活。",
                tone: Tone::Active,
                kind: StateKind::Stream,
                text: true,
            },
            Self::StreamFinal => Info {
                zh: "结束态正文输出中",
                en: "Writing answer",
                detail: "模型正在输出这一轮的交代，输出完即结束。",
                tone: Tone::Active,
                kind: StateKind::Stream,
                text: true,
            },
            Self::Subagent => Info {
                zh: "等待子代理",
                en: "Waiting for subagent",
                detail: "派出的子代理还没结束。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::Background => Info {
                zh: "等待后台任务",
                en: "Waiting for job",
                detail: "有后台任务在跑，结束或失败时模型会被叫醒。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::Failed => Info {
                zh: "本轮失败停止",
                en: "Stopped on failure",
                detail: "本轮因报错或中断停止，没有完成。",
                tone: Tone::Failure,
                kind: StateKind::Terminal,
                text: false,
            },
            Self::Editing => Info {
                zh: "修改文件中",
                en: "Editing files",
                detail: "正在写入或修改文件。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::Completed => Info {
                zh: "已完成",
                en: "Completed",
                detail: "用户本轮的指令已经办完。",
                tone: Tone::Success,
                kind: StateKind::Terminal,
                text: false,
            },
            Self::Paused => Info {
                zh: "已暂停",
                en: "Paused",
                detail: "你主动中断了本轮。",
                tone: Tone::Neutral,
                kind: StateKind::Terminal,
                text: false,
            },
            Self::Compacting => Info {
                zh: "压缩上下文",
                en: "Compacting",
                detail: "正在压缩上下文，暂时不能开新任务。",
                tone: Tone::Active,
                kind: StateKind::Held,
                text: false,
            },
            Self::Retrying => Info {
                zh: "等待重试",
                en: "Retrying",
                detail: "请求失败，正在退避重试。",
                tone: Tone::Waiting,
                kind: StateKind::Held,
                text: false,
            },
            Self::Queued => Info {
                zh: "排队中",
                en: "Queued",
                detail: "指令已收到，还没开始执行。",
                tone: Tone::Waiting,
                kind: StateKind::Held,
                text: false,
            },
        }
    }

    pub fn zh(self) -> &'static str {
        self.info().zh
    }
    pub fn en(self) -> &'static str {
        self.info().en
    }
    pub fn detail(self) -> &'static str {
        self.info().detail
    }
    pub fn tone(self) -> Tone {
        self.info().tone
    }
    pub fn kind(self) -> StateKind {
        self.info().kind
    }

    /// Whether this state rides with streaming body text.
    pub fn carries_text(self) -> bool {
        self.info().text
    }

    /// Whether the host must re-send this state while it stays true.
    pub fn needs_heartbeat(self) -> bool {
        self.kind() != StateKind::Terminal
    }

    /// Whether the session is actively doing something.
    pub fn is_busy(self) -> bool {
        self.tone() == Tone::Active
    }
}

const ALL: [SessionState; 16] = [
    SessionState::Idle,
    SessionState::Thinking,
    SessionState::Tool,
    SessionState::AwaitingApproval,
    SessionState::AwaitingUser,
    SessionState::StreamNarration,
    SessionState::StreamFinal,
    SessionState::Subagent,
    SessionState::Background,
    SessionState::Failed,
    SessionState::Editing,
    SessionState::Completed,
    SessionState::Paused,
    SessionState::Compacting,
    SessionState::Retrying,
    SessionState::Queued,
];
