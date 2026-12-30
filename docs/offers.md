# Get more out of what you pay for

Some makers give more usage to people who already have a plan, to open projects and to small
companies. Most of it has to be claimed, and much of it expires. `spool offers` names what fits
the accounts in your pool:

```sh
spool offers
```

What ends within three days stands at the top, and in JSON under `ends_soon`: a free
[weekly reset](usage.md#use-a-free-claude-reset) that nobody has used, and every offer below on its last days.

**Spool claims nothing, applies for nothing and changes no data setting.** You do that on the
page of the maker.

Offers change. **Read** is the day on which somebody last read the page. `spool news check`
looks at the pages of the offers that fit you: if one still names the same amounts, Spool counts
that day instead, and if not, it tells you. In Spool's own repository it can [write the row
anew](news.md#let-it-run-by-itself). After 60 days without a look, `spool offers` says that a
row is old.

## What must never see private code

Some offers are paid for with your data: the maker may train on what you send and on what comes
back. Use those only for code that is public already.

- **Never for private or customer code:** an OpenAI project that shares its traffic, the unpaid tier
  of the Gemini API, Muse Code with Contributor mode on, and OpenRouter with logging or training
  switched on.
- **Only after you switched training off:** Devin (**Settings → General → Allow training**, on
  Teams only an administrator) and Copilot Free, Pro and Pro+ (**Copilot settings → Privacy**).
- **For everything else,** look at the data settings of the account before you connect it.

[Mark an account that shares its traffic](providers.md#an-account-that-shares-its-traffic) in your
pool. Then Spool gives it only work on public repositories.

## You have a plan

| Offer | From | For | You get | You give | Read | Until |
| --- | --- | --- | --- | --- | --- | --- |
| [API credits with a Claude plan](https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers) | Anthropic | Claude Max, Ultra or Team that is seven days old | $100, $200, or $20 or $100 for each seat up to $500, each month. Not for Claude Code. Claim it in claude.ai under Settings → Billing → API credits | No data. You link one organization and cannot change it yourself | 2026-12-23 | |
| [API credits with a ChatGPT plan](https://help.openai.com/en/articles/20001626-api-credits-benefit-for-eligible-chatgpt-subscriptions) | OpenAI | ChatGPT Pro or Business that is seven days old, if you own the plan and the organization | $100, $200 or $500, or $20 or $100 for each seat up to $500, each month. Not for Codex. Claim it in ChatGPT under Settings → Billing | No data | 2026-12-23 | |
| [API credits with a Google AI plan](https://aistudio.google.com/docs/google-ai-plans) | Google | Google AI Pro or Ultra | $10, $40 or $100 each month. Claim it in AI Studio | No data for most models. You pay in about five dollars first | 2026-12-23 | |
| [Gemini in other coding agents](https://blog.google/innovation-and-ai/technology/developers-tools/google-ai-ultra-eligible-coding-agents/) | Google | Google AI Ultra, personal | Gemini 4 in **OpenCode**, Pi, Amp and others, beside the usual limits | Not stated | 2026-12-23 | 2027-01-09 |
| [Contributor mode of Muse Code](https://dev.meta.ai/help/subscriptions/what-is-a-muse-code-subscription) | Meta | Every plan of Muse Code | More usage of the same plan with **Contributor** mode | **Your prompts, code and files, for training.** On by default, but off in calls that Spool makes | 2026-12-23 | |

What you do not use of the first two expires with the billing cycle. [Connect the
organization](providers.md#api-credits) that has the credit. Then [tell Spool how much there is and
when it ends](usage.md#credits-that-expire), and it is spent evenly up to that day:

```sh
spool credit anthropic --left 200 --of 200 --ends 2030-01-20 --monthly
```

## You pay for an API

| Offer | From | For | You get | You give | Read | Until |
| --- | --- | --- | --- | --- | --- | --- |
| [Tokens for shared traffic](https://help.openai.com/en/articles/10306912-sharing-feedback-evaluation-and-fine-tuning-data-and-api-inputs-and-outputs-with-openai) | OpenAI | Organizations that see the offer in their sharing settings | Each day up to **1 million** tokens of the large models and **10 million** of the small ones, or a quarter of that if you bought little so far. It costs nothing extra | **What you send and what comes back, for training,** from the projects you choose | 2026-12-23 | |

- Make a project for public code only. An owner then picks **Enabled for selected projects** in the
  [sharing settings](https://platform.openai.com/settings/organization/data-controls/sharing).
- It counts from the moment you switch it on, and you can switch it off at any time. The page does
  not say what happens to what you shared before.
- What goes over the limit is charged, and so is all of the request that crosses it. Set a budget.
- There is no end date. OpenAI promises 30 days' notice.

## You maintain an open project

| Offer | From | For | You get | You give | Read | Until |
| --- | --- | --- | --- | --- | --- | --- |
| [Codex for Open Source](https://openai.com/form/codex-for-oss/) | OpenAI | Main maintainers of projects that many use. Others may explain why | **ChatGPT Pro** for six months | What you write in the form | 2026-12-23 | |
| [Codex Open Source Fund](https://openai.com/form/codex-open-source-fund/) | OpenAI | Projects that use Codex CLI and OpenAI's models | Up to $25,000 of API credits | A plan for the credits | 2026-12-23 | |
| [Claude for Open Source](https://www.anthropic.com/claude-for-oss-terms) | Anthropic | A GitHub account two years old, and for example 500 dependent repositories or 20 outside contributors in a year. Others may explain why | **Claude Ultra** for six months | Anthropic may name you. A plan you pay for is paused | 2026-12-23 | |
| [Grok for Builders](https://grok.com/builders) | xAI | Developers and maintainers who build with Grok | The **Ultra** plan. For how long is not stated | Not stated | 2026-12-23 | |
| [Copilot Pro for maintainers](https://docs.github.com/en/copilot/how-tos/copilot-on-github/set-up-copilot/enable-copilot/set-up-for-teachers-and-os-maintainers) | GitHub | Maintainers of "popular" projects, checked again each month | **Copilot Pro** | Your use trains models until you [switch that off](https://blog.github.com/news-insights/company-news/updates-to-github-copilot-interaction-data-usage-policy/) | 2026-12-23 | |
| [Devin for open source](https://cognition.com/blog/open-source-initiative-is-back) | Cognition | Projects with over 100 forks. Fewer are considered | $500 of credits | [Training is on](https://docs.devin.ai/admin/security) until you switch it off | 2026-12-23 | |

If your project offers issues to agents, others can [lend you theirs](contribute.md).

## You are a small company

| Offer | From | For | You get | You give | Read | Until |
| --- | --- | --- | --- | --- | --- | --- |
| [Devin for Startups](https://devin.ai/startups) | Cognition | Backed by investors, or paid by yourself with "significant market traction" | $15k of credits, and as much again as you buy, up to $50k | [Training is on](https://docs.devin.ai/admin/security) until you switch it off | 2026-12-23 | |
| [AWS Activate](https://aws.amazon.com/startups/credits/) | AWS | Paid by yourself, under ten years old | $1,000, for some up to $5,000. Also for [models of others on Bedrock](https://aws.amazon.com/activate/terms) | No data | 2026-12-23 | |
| [Azure for startups](https://learn.microsoft.com/en-us/startups/changes-microsoft-for-startups) | Microsoft | New to Azure | $1,000 for 90 days, then $4,000 for 180. Not for Claude | No data | 2026-12-23 | |
| [Google Cloud for startups](https://cloud.google.com/startup) | Google | Under two years old, with plans to raise money | $2k, only for Google's own models | No data | 2026-12-23 | |

## When an offer changes

This page is the only list: `spool offers` reads the same tables. If you know better, or know an
offer that is missing, [send the change](https://github.com/ashlrai/spool/blob/main/CONTRIBUTING.md).
Read the page of the maker first, and put that day under **Read**. What stands under **You get**
as an amount or in bold is what `spool news check` looks for on that page.
