package com.keepwork.mobile;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import com.keepwork.mobile.CompanionSession.PickerRows;
import com.keepwork.mobile.RelayClient.SessionSummary;
import java.util.HashSet;
import java.util.Set;
import com.keepwork.mobile.CompanionSession.Target;
import com.keepwork.mobile.CompanionSession.Track;

/** Exercises the production identity and late-receipt rules without a login or a running Relay. */
public final class CompanionSessionTest {
    private static Target target(String login, String token, String role, String backend,
                                 String account, String workspace, String session, String draft) {
        return new Target(new RelayStore.HostProfile("mac", "My Mac", "https://example.invalid", token),
                login, role, backend, account, workspace, session, draft, "identical label");
    }
    private static void require(boolean expected) {
        if (!expected) throw new AssertionError();
    }
    private static Track unknown(Target owner) {
        Track track = new Track(owner, "A-1", null, true);
        track.draftDigest = ConversationTimeline.digest("原稿");
        return track;
    }

    private static void replacementCancelsSlowSelection() {
        CompanionSession.Selection selection = new CompanionSession.Selection();
        Object picker = new Object();
        require(!selection.consume(picker));
        selection.committed(picker);
        require(!selection.consume(null) && !selection.consume(new Object()));
        require(selection.consume(picker) && !selection.consume(picker));
        selection.committed(picker);
        require(selection.replace(true, true));
        require(!selection.consume(picker));
        long slow = selection.epoch;
        require(!selection.replace(false, true)); // unavailable engine must re-enable the controls
        require(selection.epoch != slow); // late response cannot commit
        selection.retry = () -> { throw new AssertionError("obsolete retry"); };
        require(!selection.replace(false, true) && selection.retry == null);
        require(!selection.replace(true, false)); // a new draft commits immediately
        require(selection.replace(true, true));
    }

    private static void reconnectPreservesUnconfirmedAction() {
        CompanionSession.Selection choice = new CompanionSession.Selection();
        require(choice.disconnected("offline").equals("offline"));
        choice.retry = () -> choice.replace(true, true);
        choice.failure = "switch failed";
        require(choice.summary("ready").equals("switch failed"));
        choice.warn("unconfirmed");
        long firstSync = choice.warningRevision;
        require(choice.disconnected("offline").equals("unconfirmed\nswitch failed\noffline"));
        require(choice.summary("ready").equals("unconfirmed\nswitch failed"));
        choice.warn("unconfirmed"); // same text but a different operation
        require(!choice.acknowledge(firstSync));
        require(choice.summary("ready").equals("unconfirmed\nswitch failed"));
        require(choice.acknowledge(choice.warningRevision));
        require(!choice.acknowledge(choice.warningRevision));
        require(choice.summary("ready").equals("switch failed"));
        require(choice.retry != null);
        choice.retry.run();
        require(choice.retry == null && choice.summary("ready").equals("ready"));
        choice.warn("verify");
        choice.replace(false, false); // cancel the selection, keep the current target
        require(choice.summary("cancelled").equals("verify"));
        require(choice.acknowledge(choice.warningRevision));
        require(choice.summary("ready").equals("ready"));
        require(choice.summary("running").equals("running"));
    }

    private static void restoresTitleFromLegacyCatalog() {
        Target recent = target("u", "pair", "gpt", "codex", "acc", "work", "a", "conv");
        SessionSummary row = new SessionSummary("a", "", "conv", "gpt", "codex",
                "work", "", "晨会", "completed", 1, "mcp", "", "acc", false);
        List<SessionSummary> catalog = Collections.singletonList(row);
        require(recent.withTitle("", Collections.emptyList()) == recent);
        Target restored = recent.withTitle("", catalog);
        require(restored.title.equals("晨会") && restored.key.equals(recent.key));
        require(restored.withTitle("已改名", catalog).title.equals("已改名"));
        for (int i = 0; i < 6; i++) {
            String[] fields = {"gpt", "codex", "acc", "work", "a", "conv"};
            fields[i] += "-other";
            Target other = target("u", "pair", fields[0], fields[1], fields[2], fields[3], fields[4], fields[5]);
            require(other.withTitle("", catalog) == other);
        }
        Target draft = target("u", "pair", "gpt", "codex", "acc", "work", "", "conv");
        require(draft.withTitle("", catalog) == draft);
    }

    private static SessionSummary row(String id, String ws, boolean busy) {
        return new SessionSummary(id, "", id, "gpt", "codex", ws, "", "same title", "idle",
                0, "mcp", "", "default", busy);
    }

    private static void stablePickerDuringRefresh() {
        PickerRows picker = new PickerRows();
        SessionSummary a = row("A1", "A", false), b = row("B1", "B", false), c = row("A2", "A", false);
        SessionSummary busy = row("A1", "A", true), added = row("B2", "B", false);
        picker.update(Arrays.asList(b, c, a));
        List<SessionSummary> latest = Arrays.asList(busy, b, c, added);
        require(new ArrayList<>(picker.update(latest)).equals(Arrays.asList(b, c, busy, added)));
        require(PickerRows.current(a, latest).unavailable);
        require(PickerRows.current(row("A1", "B", false), latest) == null);
        require(PickerRows.current(b, Collections.singletonList(c)) == null);
        require(new ArrayList<>(picker.update(Arrays.asList(added, c))).equals(Arrays.asList(c, added)));
        picker.clear();
        require(new ArrayList<>(picker.update(latest)).equals(latest));
        require(picker.update(Collections.emptyList()).isEmpty());
    }

    private static void keyboardTransitionIsBoundToPausedCall() {
        require(CompanionSession.maySendText("", "", false));
        require(CompanionSession.maySendText("", "ended", false));
        require(CompanionSession.maySendText("call", "call", true));
        require(!CompanionSession.maySendText("call", "call", false));
        require(!CompanionSession.maySendText("other", "call", true));
        require(!CompanionSession.maySendText("call", "", true));
    }

    private static void foregroundVoiceAdmission() {
        require(CompanionSession.canUseWorkspace(true, true, true, false, true));
        require(!CompanionSession.canUseWorkspace(false, true, true, false, true)); // paused
        require(!CompanionSession.canUseWorkspace(true, false, true, false, true)); // focus elsewhere
        require(!CompanionSession.canUseWorkspace(true, true, false, false, true)); // hidden workspace
        require(!CompanionSession.canUseWorkspace(true, true, true, true, true)); // WebView handoff
        require(!CompanionSession.canUseWorkspace(true, true, true, false, false)); // permission UI

        String login = ConversationTimeline.digest("provider", "test-token");
        Target owner = target(login, "pair", "gpt", "codex", "acc", "work", "a", "draft");
        Target other = target(login, "pair", "gpt", "codex", "acc", "work", "b", "draft");
        // A cold workspace tap can use the same login for its initial target
        // and its request. The anonymous storage scope is never a credential.
        CompanionSession.VoiceLogin first = new CompanionSession.VoiceLogin("provider", "test-token");
        require(first.scope.equals(login));
        Target cold = new Target(null, login, "gpt", "", "default", "", "", "local", "角色聊天");
        Target refreshed = new Target(null, login, "gpt", "", "default", "", "", "local", "角色聊天");
        Target switched = new Target(null, ConversationTimeline.digest("provider", "next"), "gpt",
                "", "default", "", "", "local", "角色聊天");
        require(new CompanionSession.VoiceRequest(cold, 731, first, 0).claim(refreshed, "gpt", 0));
        CompanionSession.VoiceRequest changed = new CompanionSession.VoiceRequest(cold, 731, first, 0);
        require(!changed.claim(switched, "gpt", 0));
        require(!changed.claim(refreshed, "gpt", 0));
        CompanionSession.VoiceRequest initial = new CompanionSession.VoiceRequest(owner, 731, first, 5);
        require(initial.tapAt == 731 && initial.claim(owner, "gpt", 5));
        require(!initial.claim(owner, "gpt", 5));
        require(!new CompanionSession.VoiceRequest(owner, 731, first, 5).claim(other, "gpt", 5));
        require(!new CompanionSession.VoiceRequest(owner, 731, first, 5).claim(owner, "gpt", 6));
        for (String token : new String[]{"", null}) {
            CompanionSession.VoiceLogin guest = new CompanionSession.VoiceLogin("provider", token);
            require(guest.scope.equals(ConversationTimeline.digest("provider", "")));
            Target anonymous = target(guest.scope, "pair", "gpt", "codex", "acc", "work", "a", "draft");
            CompanionSession.VoiceRequest denied = new CompanionSession.VoiceRequest(anonymous, 731, guest, 0);
            require(!denied.signedIn() && !denied.claim(anonymous, "gpt"));
        }
        CompanionSession.VoiceRequest click = new CompanionSession.VoiceRequest(owner, 731, "provider", "test-token");
        require(click.tapAt == 731 && click.signedIn() && click.claim(owner, "gpt"));
        CompanionSession.VoiceRequest oldEpoch = new CompanionSession.VoiceRequest(owner, 731, "provider", "test-token", 5);
        require(!oldEpoch.claim(owner, "gpt", 7)); // A -> B -> A, same key but a new selection
        require(!oldEpoch.claim(owner, "gpt", 5));
        require(!click.claim(owner, "gpt")); // one gesture cannot dispatch twice
        require(!new CompanionSession.VoiceRequest(owner, 731, "provider", "").claim(owner, "gpt"));
        require(!new CompanionSession.VoiceRequest(owner, 731, "provider", null).signedIn());
        require(!new CompanionSession.VoiceRequest(owner, 731, "provider", "new-login").claim(owner, "gpt"));
        require(!new CompanionSession.VoiceRequest(owner, 731, "other", "test-token").claim(owner, "gpt"));
        require(!new CompanionSession.VoiceRequest(owner, 731, "provider", "test-token").claim(owner, "new-role"));
        CompanionSession.VoiceRequest stale = new CompanionSession.VoiceRequest(owner, 731, "provider", "test-token");
        require(!stale.claim(other, "gpt"));
        require(!stale.claim(owner, "gpt")); // switching back must not revive the tap
    }

    private static void staleCandidatesAndDuplicateActions() {
        Target a = target("login", "pair", "gpt", "codex", "default", "A", "A1", "conv");
        require(a.matchesConversation("conv"));
        require(!a.matchesConversation("other"));
        require(a.matchesConversation("")); // old Relay can omit conversationId
        SessionSummary row = row("A1", "A", false);
        require(PickerRows.eligible(row, List.of(row)));
        require(!PickerRows.eligible(row, List.of(row("A1", "A", true))));
        require(!PickerRows.eligible(row, List.of(row("A1", "B", false))));
        require(!PickerRows.eligible(row, List.of()));
        require(!CompanionSession.acceptsSubtitle("call", "call", true, false));
        require(!CompanionSession.acceptsSubtitle("call", "call", false, true));
        require(!CompanionSession.acceptsSubtitle("call", "old", false, false));
        require(!CompanionSession.acceptsSubtitle("", "", false, false));
        require(CompanionSession.acceptsSubtitle("call", "call", false, false));
        int[] renders = {0};
        CompanionSession.Observer transcript = () -> renders[0]++;
        transcript.sharedUserDraft();
        require(renders[0] == 1);
        require(CompanionSession.videoThinking("thinking", true, false, false, "ok", "ok"));
        require(!CompanionSession.videoThinking("thinking", true, false, false, "ok", "error"));
        require(!CompanionSession.videoThinking("thinking", true, false, false, "ok", null));
        require(!CompanionSession.videoThinking("speaking", true, false, false, "ok", "ok"));
        require(!CompanionSession.videoThinking("thinking", true, true, false, "ok", "ok"));
        require(!CompanionSession.videoThinking("thinking", true, false, true, "ok", "ok"));
        require(!CompanionSession.videoThinking("thinking", false, false, false, "ok", "ok"));
        CompanionSession.PendingActions actions = new CompanionSession.PendingActions();
        require(actions.begin(a.key, "approval"));
        require(!actions.begin(a.key, "approval"));
        require(actions.begin("other-owner", "approval"));
        require(actions.begin(a.key, "different-id"));
        actions.finish(a.key, "approval");
        require(actions.begin(a.key, "approval"));
    }

    private static void voiceProposalEndsOnce() {
        for (String reason : List.of("browse", "pause", "switch", "target", "call", "epoch", "confirm")) {
            List<Boolean> results = new ArrayList<>();
            CompanionSession.VoiceProposal proposal = new CompanionSession.VoiceProposal(
                    "A", "call", 3, "任务", (ok, note) -> results.add(ok));
            if (reason.equals("browse")) proposal.reject();
            java.util.function.BiConsumer<Boolean, String> reply = proposal.claim(reason.equals("target") ? "B" : "A",
                    reason.equals("call") ? "new" : "call", reason.equals("epoch") ? 4 : 3,
                    reason.equals("pause"), reason.equals("switch"));
            require((reply != null) == reason.equals("confirm"));
            if (reply != null) reply.accept(true, "已接收");
            // Neither a stale button after resume nor a second teardown can replay the tool.
            require(proposal.claim("A", "call", 3, false, false) == null);
            proposal.reject();
            require(results.equals(List.of(reason.equals("confirm"))));
        }
    }

    private static void pendingVoiceDispatch() {
        for (String boundary : List.of("create", "disk", "sent")) {
            List<Boolean> replies = new ArrayList<>();
            CompanionSession.VoiceDispatch dispatch =
                    new CompanionSession.VoiceDispatch((ok, note) -> replies.add(ok));
            require(dispatch.pending());
            if (boundary.equals("create")) dispatch.cancel(); // before createSession returns
            require(dispatch.pending() != boundary.equals("create"));
            if (boundary.equals("disk")) dispatch.cancel(); // after creation, before sendTurn
            boolean sent = dispatch.beginSend();
            require(sent == boundary.equals("sent"));
            dispatch.cancel(); // cannot retract a request that has started
            require(!dispatch.beginSend()); // resume cannot revive an old confirmation
            require(dispatch.finish(true, "已接收") == sent);
            require(!dispatch.finish(true, "晚到回执"));
            require(replies.equals(List.of(sent)));
        }
    }

    private static void spokenScreenInvitation() {
        for (String phrase : new String[]{"开启看屏", "帮我看下手机屏幕", "帮我看看我现在的手机屏幕",
                "看看我的屏幕", "帮我开一下看屏幕", "小龙女，能不能帮我看屏？",
                "请看我现在的手机屏幕，直接说出图形的颜色、形状和三位数字。"}) {
            if (!ScreenInvitation.requested(phrase)) throw new AssertionError(phrase);
        }
        for (String phrase : new String[]{"别再看手机屏幕", "不用帮我开看屏了", "不要看我的屏幕",
                "不能看我的屏幕", "我今天一直在看屏幕", "请帮我打开电视", "看看我的电脑屏幕",
                "请看手机屏幕上的校验码", "看看我的屏幕，里面是助记词", "请看我手机屏幕，算了"}) {
            if (ScreenInvitation.requested(phrase)) throw new AssertionError(phrase);
        }
        ScreenInvitation invite = new ScreenInvitation();
        invite.userSpeech("voice1", "看看我的屏幕", false);
        require(!invite.pending("voice1"));
        invite.userSpeech("voice1", "看看我的屏幕", true);
        require(invite.pending("voice1") && !invite.pending("redial"));
        invite.userSpeech("voice1", "请", false);
        require(invite.pending("voice1"));
        invite.userSpeech("voice1", "请不要看了", false);
        require(!invite.pending("voice1"));
        invite.userSpeech("voice1", "开启看屏", true);
        invite.userSpeech("voice1", "今天天气很好", true);
        require(!invite.pending("voice1"));
        invite.userSpeech("voice1", "开启看屏", true);
        invite.clear();
        require(!invite.pending("voice1"));

        PhoneScreenActivity.Launch start = new PhoneScreenActivity.Launch();
        require(!start.take(0));
        long first = start.begin();
        long retry = start.begin();
        require(!start.take(first) && start.take(retry) && !start.take(retry));
        long blocked = start.begin();
        require(start.take(blocked) && !start.take(blocked)); // timeout wins over a late launch
    }

    private static void currentScreenVoiceIdentity() {
        CompanionSession.VoiceLogin login = new CompanionSession.VoiceLogin("provider","example");
        Target screen = target(login.scope,"pair","gpt","codex","acc","work","a","draft");
        Target other = target(login.scope,"other","gpt","codex","acc","work","a","draft");
        require(screen.voiceOwner(login, "gpt",screen.host,screen.host));
        require(!screen.voiceOwner(login, "gpt",other.host,screen.host));
        require(!screen.voiceOwner(login, "gpt",screen.host,other.host));
        require(!screen.voiceOwner(login, "gpt",null,screen.host));
        require(!screen.voiceOwner(login, "deepseek",screen.host,screen.host));
        require(!screen.voiceOwner(new CompanionSession.VoiceLogin("provider","new"), "gpt",screen.host,screen.host));
        require(!screen.voiceOwner(new CompanionSession.VoiceLogin("provider",""), "gpt",screen.host,screen.host));
        Target local = new Target(null, login.scope, "gpt", "", "default", "", "", "local", "角色聊天");
        require(local.voiceOwner(login, "gpt",null,null));
        require(!local.voiceOwner(login, "gpt",null,screen.host));
        require(!local.voiceOwner(login, "gpt",screen.host,screen.host));
        require(screen.voiceOwner(login, "gpt",screen.host,null));
    }

    public static void main(String[] args) {
        currentScreenVoiceIdentity();
        spokenScreenInvitation();
        pendingVoiceDispatch();
        voiceProposalEndsOnce();
        staleCandidatesAndDuplicateActions();
        foregroundVoiceAdmission();
        require(CompanionSession.mayAutoAttach(false, false, false, false));
        require(!CompanionSession.mayAutoAttach(false, true, false, false)); // pending local text response
        require(!CompanionSession.mayAutoAttach(true, false, false, false)); // local call
        require(!CompanionSession.mayAutoAttach(false, false, true, false)); // explicit selection in progress
        require(!CompanionSession.mayAutoAttach(false, false, false, true)); // prior selection already committed
        keyboardTransitionIsBoundToPausedCall();
        replacementCancelsSlowSelection();
        reconnectPreservesUnconfirmedAction();
        restoresTitleFromLegacyCatalog();
        stablePickerDuringRefresh();
        Target a = target("u", "pair", "gpt", "codex", "acc", "work", "a", "draft");
        Set<String> keys = new HashSet<>();
        keys.add(a.key);
        for (int i = 0; i < 7; i++) {
            String[] fields = {"u","pair","gpt","codex","acc","work","a"};
            fields[i] += "-other";
            Target b = target(fields[0],fields[1],fields[2],fields[3],fields[4],fields[5],fields[6],"draft");
            require(keys.add(b.key));
            require(a.route.equals(b.route) == (i == 6));
            require(a.grant.equals(b.grant) == (i != 0 && i != 1 && i != 5));
            if (i >= 2) require(!a.matches(b.session, b.workspace, b.backend, b.account, b.role));
        }
        Target fresh = target("u", "pair", "gpt", "codex", "acc", "work", "", "fresh");
        require(!fresh.key.equals(a.key) && fresh.route.equals(a.route));
        require(fresh.matches("a", "work", "codex", "acc", "gpt"));
        require(!fresh.matches("", "work", "codex", "acc", "gpt"));
        require(!fresh.matches("b", "work", "codex", "default", "gpt"));
        require(!fresh.key.equals(target("u", "pair", "gpt", "codex", "acc", "work", "", "other").key));
        Track pending = unknown(a);
        require(!pending.reconcile("B-1", "accepted", "原稿") && pending.unknown);
        require(!pending.reconcile("A-1", "unknown", "原稿") && pending.unknown);
        require(!pending.reconcile("A-1", "unrecognized", "原稿") && pending.unknown);
        require(pending.reconcile("A-1", "accepted", "原稿") && !pending.unknown);
        require(!pending.reconcile("A-1", "accepted", "原稿"));
        Track edited = unknown(a);
        require(!edited.reconcile("A-1", "accepted", "新稿") && !edited.unknown);
        Track rejected = unknown(a);
        require(!rejected.reconcile("A-1", "rejected", "原稿") && !rejected.unknown);
        System.out.println("Companion target isolation and late receipt checks passed");
    }
}
