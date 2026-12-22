package com.keepwork.mobile;

import static com.keepwork.mobile.V5OverlayLayout.*;
import com.keepwork.mobile.CompanionNavigation.Login;
import com.keepwork.mobile.CompanionNavigation.Login.Return;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

public final class V5EntryCheck {
    static void check(boolean ok, String key) {
        if (!ok) throw new AssertionError(key);
    }
    static void login() {
        Login login = new Login();
        login.begin("A", true);
        long old = login.capture();
        long nav = login.navigate();
        check(login.consume(old,true,true,true,"A")==Return.NONE,"stale same URL");
        check(login.consume(nav,true,false,true,"A")==Return.NONE,"hidden");
        check(login.consume(nav,false,true,true,"A")==Return.NONE,"no identity");
        check(login.consume(nav,true,true,true,"A")==Return.OVERLAY,"restore");
        check(login.consume(nav,true,true,true,"A")==Return.NONE && !login.pending(),"duplicate");
        login.begin("A",true);
        long first = login.capture();
        login.begin("B",true);
        check(login.consume(first,true,true,true,"A")==Return.NONE,"superseded");
        check(login.consume(login.capture(),true,true,true,"A")==Return.HOME,"changed target");
        login.begin("A",true);
        check(login.consume(login.capture(),true,true,false,"A")==Return.HOME,"overlay gone");
        login.begin("A",false);
        check(login.consume(login.capture(),true,true,true,"A")==Return.HOME,"full");
        login.begin("A",true);
        long cancelled = login.capture();
        login.cancel();
        check(login.consume(cancelled,true,true,true,"A")==Return.NONE,"cancel");
    }
    static void toolbar() {
        for (V5Toolbar tb : List.of(V5Toolbar.idle(false,false),V5Toolbar.idle(true,false),
                V5Toolbar.call("speaking",false,false,false),V5Toolbar.call("listening",false,false,false),
                V5Toolbar.call("paused",false,true,false),V5Toolbar.idle(true,false).editor())) {
            for (float scale : new float[]{1f,2f,2.625f,3f}) {
                Input in = new Input(new Box(9,37,(int)(393*scale),(int)(852*scale)),
                        scale,new Anchor(0.5f,0.6f,false),tb);
                Result r = place(in);
                check(r.bar.height==in.dp(44),"bar");
                for (V5Toolbar.Action action : tb.actions) {
                    if (action==V5Toolbar.Action.DRAFT) continue;
                    Box icon = r.icons.get(action), hit = r.hits.get(action);
                    check(icon.width==in.dp(20) && icon.height==icon.width,"icon "+action);
                    check(hit.width==in.dp(44) && hit.height==hit.width,"hit "+action);
                    if (action==V5Toolbar.Action.START) check(r.micCircle.width==in.dp(38),"mic");
                }
            }
        }
    }
    public static void main(String[] args) throws Exception {
        login();
        check(CompanionNavigation.route(0) == CompanionNavigation.WORK, "files");
        check(CompanionNavigation.route(1) == CompanionNavigation.CHAT_TAB, "web chat");
        check(CompanionNavigation.route(2) == CompanionNavigation.GALLERY, "gallery");
        for (int page = 3; page <= 7; page++)
            check(CompanionNavigation.route(page) == page, "restored page");
        for (int page : new int[]{-1, 8, Integer.MAX_VALUE})
            check(CompanionNavigation.route(page) == CompanionNavigation.HOME, "unknown routes go home");
        for (int page : new int[]{0, 3, 4, 5})
            check(CompanionNavigation.parentPage(page) == page, "back destination");
        for (int page : new int[]{1, 2, -1, 6, 7})
            check(CompanionNavigation.parentPage(page) == CompanionNavigation.HOME, "no child loops");
        for (int page = -1; page < 9; page++) {
            boolean place = page == 6 || page == 7;
            check(CompanionNavigation.showTabs(page, true, false) == (place || page == 3), "top-level pages only");
            check(CompanionNavigation.showTabs(page, false, false) == place, "hidden on home subpages");
            check(!CompanionNavigation.showTabs(page, true, true), "IME leaves room for input");
        }
        long pause = CompanionNavigation.Focus.toggle(5000, 1000);
        check(pause == -4000 && CompanionNavigation.Focus.remaining(pause, 9000) == 4000, "pause");
        check(CompanionNavigation.Focus.toggle(pause, 9000) == 13000, "resume");
        check(CompanionNavigation.Focus.toggle(5000, 5100) == 0, "finished");
        toolbar();
        List<String> cases = Files.readAllLines(Path.of(args[0]));
        check(cases.size()==24,"panel cases");
        for (String row : cases) {
            String[] t = row.split("\t");
            boolean left = t[2].equals("left");
            Input in = new Input(new Box(10,30,Integer.parseInt(t[0]),780),1,
                    new Anchor(left?0:1,0.5f,left),V5Toolbar.idle(true,false));
            in.sizeDp = Integer.parseInt(t[1]);
            in.panel = left ? Panel.SESSION : Panel.WORKSPACE;
            Result result = place(in);
            if (t[3].equals("fallback")) {
                check(result.panel==null && result.fallback==Fallback.PANEL_WIDTH,row);
            } else {
                Box p = result.panel;
                check(p!=null && p.width==Integer.parseInt(t[4]) && result.rows.height==176,row);
                check(t[3].equals("left") ? p.right()<=result.pet.x : p.x>=result.pet.right(),row);
                check(p.x>=in.safe.x && p.right()<=in.safe.right(),row);
            }
        }
        System.out.println("PASS Android Login.consume, toolbar boxes (6 states x 4 densities), 24 shared panel cases");
    }
}
