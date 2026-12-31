const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {execFileSync} = require('node:child_process');
const ts = require('typescript');

require.extensions['.ts'] = (module, filename) => module._compile(ts.transpileModule(fs.readFileSync(filename, 'utf8'), {
    compilerOptions: {module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022},
}).outputText, filename);

function runHistoryFixture() {
    const {wechatWindowScript: source} = require('../src/core/wechatWindowScript.ts');
    const start = source.indexOf('function Test-WxHistoryStamp(');
    const end = source.indexOf('function Read-ChatWindow(', start);
    assert.ok(start >= 0 && end > start, 'Could not find the Windows history helpers');
    const functions = source.slice(start, end);
    assert.match(functions, /^function Read-WxHistory\(/m);
    const fixture = fs.readFileSync(path.join(__dirname,'fixtures/wechat-qt-history.ps1'),'utf8');
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const output = execFileSync(shell,['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:fixture.replace('# NATIVE_TEST_FUNCTIONS', () => functions), encoding:'utf8',timeout:45000,windowsHide:true});
    return JSON.parse(output);
}

test('Windows WeChat history reads only verified pages of the selected chat', {skip:process.platform !== 'win32'}, async t => {
    const cases = runHistoryFixture();
    await t.test('passive refresh reads the selected stationary viewport only', () => {
        assert.deepEqual(cases.peek.messages.map(m=>m.text), ['Previous','From WeChat']);
        assert.equal(cases.peek.messages[1].time, '21:37');
        assert.equal(cases.peek.history, undefined);
        assert.equal(cases.peek.latestVerified, undefined);
        assert.equal(cases.olderPeek.latestVerified, undefined);
        assert.equal(cases.latestPeek.latestVerified, true);
        assert.equal(cases.quotedPeek.latestVerified, true);
        assert.equal(cases.quotedPeek.messages.at(-1).text, 'Done\r\n引用 Member 的消息 : Original');
        for (const peek of [cases.multilinePeek, cases.unrelatedQuotePeek, cases.emptyQuotePeek]) {
            assert.equal(peek.latestVerified, undefined);
        }
        assert.equal(cases.stickerPeek.latestVerified,true);
        assert.equal(cases.stickerPeek.messages.at(-1).text,'[动画表情]');
        assert.equal(cases.namedStickerPeek.latestVerified,true);
        assert.equal(cases.namedStickerPeek.latestTime,'21:37');
        assert.equal(cases.otherStickerPeek.latestVerified,undefined);
        assert.equal(cases.otherStickerPeek.latestTime,undefined);
        assert.equal(cases.clippedPeek, 'chat-changed');
        assert.equal(cases.changedPeek, 'chat-changed');
        assert.equal(cases.deniedPeek, 'chat-permission');
    });
    await t.test('a truncated session preview must uniquely match the complete last bubble', () => {
        for (const peek of [cases.longGroupPeek, cases.longDirectPeek]) {
            assert.equal(peek.latestVerified, true);
            assert.equal(peek.latestTime, '21:37');
            assert.equal(peek.messages.at(-1).text, 'https://example.invalid/path?q='+'a'.repeat(230));
        }
        for (const peek of [cases.missingEllipsisPeek, cases.shortPrefixPeek,
            cases.mismatchedPrefixPeek, cases.repeatedPrefixPeek]) {
            assert.equal(peek.latestVerified, undefined);
            assert.equal(peek.latestTime, undefined);
        }
    });
    function messages(row, reason, visibleCount) {
        assert.equal(row.error, null, JSON.stringify(row));
        assert.equal(row.value.verified, true);
        assert.equal(row.value.recipient, 'Fixture chat');
        assert.equal(row.value.history.version, 2);
        assert.equal(row.value.history.maxMessages, 100);
        for (const field of ['maxScreens','days','undated']) {
            assert.equal(Object.hasOwn(row.value.history,field), false, field);
        }
        assert.equal(row.value.history.reason, reason);
        assert.equal(row.value.history.visibleCount, visibleCount);
        return row.value.messages.map(message => message.text);
    }

    await t.test('restores a middle position after the clipped top step overshoots it', () => {
        const row=cases.overshoot;
        assert.match(cases.preview,/^WX-PREVIEW /);
        const first=JSON.parse(cases.preview.slice('WX-PREVIEW '.length));
        assert.equal(first.recipient,'Fixture chat');
        assert.equal(first.verified,true);
        assert.equal(first.messages.at(-1).text,'Message 102');
        assert.ok(first.messages.length<row.value.messages.length);
        assert.ok(!cases.preview.includes('imageKey'));
        assert.equal(messages(row,'start',0).at(-1),'Message 102');
        assert.equal(row.value.history.restored,true);
        assert.equal(row.position,1);
    });

    await t.test('recognizes whole WeChat time labels without interpreting their age', () => {
        assert.deepEqual(cases.stamps, {
            '11:30':true, '昨天 21:32':true, '前天 00:00':true,
            '星期三 下午 4:30':true, '周四 09:30':true, '星期五 11:00':true,
            '12月31日 星期三 09:00':true, '2025年12月30日 23:59':true,
            '撤回了一条消息':false, '其他文字 08:30':false,
        });
    });

    await t.test('a short transcript keeps date-like message text and ignores system notices', () => {
        const row = cases.fits;
        assert.deepEqual(messages(row,'start',2), ['2025年12月30日 23:59','[图片]']);
        assert.deepEqual(messages(cases.unordered,'start',2), ['2025年12月30日 23:59','[图片]']);
        assert.deepEqual(messages(cases.stickers,'start',3), ['2025年12月30日 23:59','[图片]','[动画表情]']);
        assert.equal(cases.stickers.value.messages[2].direction,'incoming');
        assert.equal(cases.namedPreview,'[动画表情] 示例');
        assert.deepEqual(messages(cases.namedStickers,'start',3), ['2025年12月30日 23:59','[图片]','[动画表情]']);
        assert.deepEqual(row.value.messages.map(message => message.time), ['昨天 23:40','昨天 23:40']);
        assert.equal(row.value.history.screens, 1);
        assert.equal(row.value.truncated, false);
    });

    await t.test('an older sticker keeps changing frames across overlapping history pages', () => {
        const row=cases.motion;
        assert.deepEqual(messages(row,'start',3),['Message 1','[动画表情]','Message 3','Message 4','Message 5']);
        assert.equal(row.value.history.screens,3);
        assert.equal(row.value.history.restored,true);
        const sticker=row.value.messages[1];
        assert.equal(sticker.direction,'incoming');
        assert.equal(sticker.imageKey,undefined);
        assert.match(sticker.imagePreview,/^data:image\/gif;base64,R0lGODlh/);
        assert.ok(sticker.imagePreview.length<=96*1024);
        assert.deepEqual([...new Set(row.colors)].sort(),['blue','red']);
        assert.equal(row.animatedViews,1,'do not re-record the sticker on overlap or restoration');
    });

    await t.test('recognizes a WeChat 4 video between text bubbles and checks recycled durations', () => {
        assert.deepEqual(messages(cases.videos,'start',3),['Before','[视频]','After']);
        assert.deepEqual(cases.videos.value.messages[1],{text:'[视频]',videoDuration:'0:20',time:'04:59',direction:'incoming'});
        assert.equal(cases.videos.value.messages[2].time,'04:59');
        assert.equal(cases.durationChanged,true);
        assert.equal(cases.videoOverlap,0);
        assert.deepEqual(messages(cases.invalidVideo,'start',2),['Before','After']);
    });

    await t.test('only covered avatar slots are rendered, in one batch per viewport', () => {
        assert.equal(cases.batchesBeforeCovered, 0);
        assert.deepEqual(cases.directionBatches, [
            [10,50,230,105, 10,110,230,165, 10,290,230,345],
            [10,140,230,350], // lower edge clipped at the transcript boundary
        ]);
        assert.deepEqual(cases.covered, [
            {text:'Shared',direction:'outgoing'},
            {text:'[图片]',direction:'incoming'},
            {text:'Shared',direction:'incoming'},
            {text:'No evidence'},
            {text:'Still covered'},
        ]);
    });

    await t.test('the verified viewport fills initial blanks by runtime ID even with reversed duplicates', () => {
        const row=cases.directionInitial;
        assert.deepEqual(messages(row,'start',5), ['Shared','[图片]','Shared','No evidence','Still covered']);
        assert.deepEqual(row.value.messages.map(m => m.direction), ['outgoing','incoming','incoming',undefined,undefined]);
        assert.equal(cases.directionInitialConflict.error,'chat-changed');
        assert.equal(cases.directionInitialConflict.value,null);
    });

    await t.test('a recycled row discards its rendered side and the 38px avatar threshold is enforced', () => {
        assert.deepEqual(cases.recheckedRects,[10,50,230,105, 10,110,230,148]);
        assert.deepEqual(cases.recycledSlots,[
            {text:'Before rendering'},
            {text:'Complete',direction:'outgoing'},
            {text:'Too short'},
        ]);
    });

    await t.test('overlap fills only confirmed directions and rejects a conflicting alignment as a unit', () => {
        const row=cases.directionOverlap;
        assert.deepEqual(messages(row,'start',3), ['Oldest','Repeated','Repeated','Newest']);
        assert.deepEqual(row.value.messages.map(m => m.direction), ['outgoing','incoming','outgoing',undefined]);
        const conflict=cases.directionOverlapConflict;
        assert.deepEqual(messages(conflict,'unverified',3), ['Repeated','Repeated','Newest']);
        assert.equal(conflict.value.history.unverifiedReason,'gap');
        assert.deepEqual(conflict.value.messages.map(m => m.direction), [undefined,'incoming',undefined]);
    });

    await t.test('an unknown intermediate view cannot hide a direction conflict across three pages', () => {
        const row=cases.directionTripleConflict;
        assert.deepEqual(messages(row,'unverified',2), ['Middle','Shared','Newest']);
        assert.equal(row.value.history.unverifiedReason,'gap');
        assert.deepEqual(row.value.messages.map(m => m.direction),[undefined,'incoming',undefined]);
    });

    await t.test('a tall bubble retains its upper avatar evidence after both ends match', () => {
        assert.deepEqual(cases.tallEdges,[{text:'Tall'},{text:'Tall',direction:'outgoing'}]);
        const row=cases.directionTall;
        assert.deepEqual(messages(row,'start',1), ['Oldest','Tall','Newest']);
        assert.deepEqual(row.value.messages.map(m => m.direction), ['incoming','outgoing','incoming']);
    });

    await t.test('continues past old dates and preserves labels across overlapping pages', () => {
        const row = cases.dated;
        assert.deepEqual(messages(row,'start',3), ['更早','旧消息','前天第一条','前天第二条','昨天第一条','重复','重复','今天']);
        assert.deepEqual(row.value.messages.map(message => message.time), [
            '2025年11月20日 18:00','2025年12月30日 23:59',
            '2025年12月31日 00:00','2025年12月31日 00:00','昨天 19:00','昨天 19:00','昨天 19:00','11:00',
        ]);
        assert.equal(row.value.truncated, false);
        assert.equal(row.value.history.restored, true);
        assert.equal(row.position, 0);
    });

    await t.test('a complete chat needs no time labels', () => {
        const row = cases.undated;
        assert.deepEqual(messages(row,'start',3), ['没有时间条','早期消息','最近消息']);
        assert.equal(row.value.truncated, false);
    });

    function expectedMessages(count) {
        const retained = Math.min(count,100);
        return Array.from({length:retained},(_,i) => {
            const id = count-retained+i+1;
            return [9,10,89,90].includes(id) ? '重复' : 'Message '+id;
        });
    }

    for (const [count,visible] of [[99,11],[100,12],[102,14]]) {
        await t.test(count+' bubbles across twelve screens count once each, excluding separators', () => {
            const row = cases['count'+count];
            const capped = count >= 100;
            assert.deepEqual(messages(row,capped?'limit':'start',visible), expectedMessages(count));
            assert.equal(row.value.truncated, capped);
            assert.equal(row.value.history.restored, true);
            assert.equal(row.down, 11);
            assert.equal(row.position, 0);
            if (capped) assert.equal(row.up, 11, 'no extra scroll after reaching 100 messages');
        });
    }

    await t.test('seeks the latest messages from an older viewport without widening drafting access', () => {
        const row = cases.scrolled;
        assert.deepEqual(messages(row,'limit',0), expectedMessages(102));
        assert.equal(row.value.history.restored, true);
        assert.equal(row.position, 3);
    });

    await t.test('a blank chat gets a bounded loading probe without fabricating a successful empty history', () => {
        assert.deepEqual(messages(cases.empty,'unverified',0), []);
        assert.equal(cases.empty.value.history.unverifiedReason,'empty');
        assert.equal(cases.empty.up,1);
        assert.equal(cases.empty.down,1);
        assert.deepEqual(messages(cases.delayed,'start',0), ['Loaded later','Latest']);
    });

    await t.test('after 27 messages a rebuilt list can land between old wheel offsets', () => {
        const row=cases.drift;
        assert.ok(row.recovery.returns > 0);
        assert.deepEqual(messages(row,'limit',5), expectedMessages(260));
        assert.equal(row.value.history.restored,true);
        assert.equal(row.position,0);
    });

    await t.test('a shifted anchor requires a unique layout, distinct texts and consistent directions', () => {
        assert.deepEqual(cases.anchors, {unique:1, ambiguousRejected:true, repeatedRejected:true, resized:null, conflict:null});
    });

    await t.test('batches a distant seek and accounts for a partial wheel step at the newest edge', () => {
        const row = cases.distant;
        assert.deepEqual(messages(row,'limit',0), expectedMessages(260));
        assert.ok(row.seekRequests < 293/2, 'one viewport read per wheel tick is too slow');
        assert.equal(row.edgeClipped, true);
        assert.equal(row.value.history.restored, row.position === 293);
        assert.ok(Math.abs(row.position-293) < 16, 'restoration missed the original viewport');
    });

    await t.test('wheel acceleration in a 415px viewport preserves a continuous run of 100 bubbles', () => {
        const row = cases.accelerated;
        assert.deepEqual(messages(row,'limit',5), expectedMessages(260));
        assert.ok(row.maxUpBatch > 1 && row.maxUpBatch <= 3);
        assert.equal(row.value.history.restored, true);
        assert.equal(row.position, 0);
    });

    for (const scenario of ['jump-transient','jump-stalled','jump-recover','jump-large']) {
        await t.test(scenario+' rechecks a gap after 27 bubbles and resumes only on a verified overlap', () => {
            const row = cases[scenario];
            assert.equal(row.recovery.jumped, true);
            assert.ok(row.recovery.reads > 0);
            if (scenario === 'jump-transient' || scenario === 'jump-stalled') {
                assert.equal(row.recovery.rewinds, 0);
            } else {
                assert.ok(row.recovery.rewinds > 0 && row.recovery.rewinds < 50);
            }
            assert.equal(row.recovery.resumed, true);
            assert.ok(row.up < 2*cases.accelerated.up, 'resume batched reading after recovery');
            assert.deepEqual(messages(row,'limit',5), expectedMessages(260));
            assert.equal(row.value.history.restored, true);
            assert.equal(row.position, 0);
        });
    }

    await t.test('changing only the synthetic recipient does not affect recovery, order or limits', () => {
        const first=cases['jump-recover'].value;
        const other=cases.otherRecipient.value;
        assert.notEqual(other.recipient,first.recipient);
        assert.deepEqual(other.history,first.history);
        assert.deepEqual(other.messages,first.messages);
    });

    await t.test('a rebuilt viewport returns to the 53-message boundary and resumes in small steps', () => {
        const row = cases['jump-rebuild'];
        assert.ok(row.recovery.returns > 0);
        assert.deepEqual(messages(row,'limit',5), expectedMessages(260));
        assert.equal(row.recovery.resumed, true);
        assert.equal(row.value.history.restored, true);
        assert.equal(row.position, 0);
    });

    for (const [scenario,text] of [['jump-rebuild-repeat','OK'],['jump-rebuild-images','[图片]']]) {
        await t.test(scenario+' cannot rebind all-new controls from an ambiguous matching viewport', () => {
            const row = cases[scenario];
            assert.ok(row.recovery.generation > 0 && row.recovery.returns > 0);
            assert.equal(row.recovery.resumed, false);
            const retained = expectedMessages(260).slice(-53);
            retained.fill(text,0,6);
            assert.deepEqual(messages(row,'unverified',5), retained);
            assert.equal(row.value.history.unverifiedReason,'gap');
            assert.equal(row.value.truncated,true);
        });
    }

    await t.test('interruption at the rebuilt boundary cancels the retry and prevents further movement', () => {
        const input = cases['jump-rebuild-input'];
        const changed = cases['jump-rebuild-switch'];
        for (const row of [input,changed]) {
            assert.ok(row.recovery.returns > 0);
            assert.equal(row.recovery.aborted, true);
            assert.equal(row.position, row.recovery.boundary);
        }
        assert.deepEqual(messages(input,'interrupted',5), expectedMessages(260).slice(-53));
        assert.equal(input.value.history.verifiedImageRange,undefined);
        assert.equal(input.value.history.restored,false);
        assert.equal(changed.error, 'chat-changed');
        assert.equal(changed.value, null);
    });

    for (const [scenario,count] of [['jump-gap',27],['jump-loop',53]]) {
        await t.test(scenario+' stops within a bounded number of retries and retains only verified bubbles', () => {
            const row = cases[scenario];
            assert.ok(row.recovery.rewinds > 0);
            assert.ok(row.up+row.down+row.recovery.reads < 100, 'no unbounded scroll or recheck loop');
            if (scenario === 'jump-loop') assert.ok(row.recovery.returns > 0);
            assert.equal(row.recovery.resumed, false);
            assert.deepEqual(messages(row,'unverified',5), expectedMessages(260).slice(-count));
            assert.equal(row.value.history.verifiedImageRange,true);
            assert.equal(row.value.history.unverifiedReason, 'gap');
            assert.equal(row.value.truncated, true);
            assert.equal(row.position, 0);
        });
    }

    for (const [height,period,start] of [[310,3,0],[415,2,743],[600,5,0],[820,4,1497]]) {
        await t.test(height+'px viewport retains the exact latest 100 mixed bubbles across fractional offsets', () => {
            const row = cases['mixed-'+height];
            const texts = messages(row,'limit',start ? 0 : 1);
            const ids = Array.from({length:100},(_,i) => i+61);
            assert.deepEqual(row.value.messages.map(message => message.fixtureId), ids);
            assert.deepEqual(texts, ids.map(id => {
                if (id%period === 0) return '[图片]';
                return [2,3].includes(id%8) ? '重复' : 'Message '+id;
            }));
            assert.equal(row.value.messages.at(-1).time, '10:33');
            assert.equal(row.value.history.restored, row.position === start);
            assert.ok(Math.abs(row.position-start) <= 37.5/2, 'returned within half a single wheel step');
        });
    }

    await t.test('varying wheel acceleration, image density and starting position preserves every ordinal', () => {
        assert.equal(cases.matrix.length,36);
        const latest=Array.from({length:100},(_,i) => i+61);
        for (const row of cases.matrix) {
            const name='synthetic layout '+row.index;
            assert.equal(row.error,null,name);
            assert.equal(row.history.reason,'limit',name);
            assert.deepEqual(row.ids,latest,name);
            assert.equal(row.history.restored,row.delta===0,name);
            assert.ok(row.delta<=row.probe/2,name+' drifted '+row.delta+'px');
        }
    });

    await t.test('real row parser retains only comparison data for partially visible text and images', () => {
        const {topEdge,bottomEdge}=cases;
        assert.deepEqual(topEdge.partial,{text:'[图片]'});
        assert.deepEqual(bottomEdge.partial,{text:'Clipped bottom'});
        assert.deepEqual([topEdge.sawTop,topEdge.sawBottom],[false,true]);
        assert.deepEqual([bottomEdge.sawTop,bottomEdge.sawBottom],[true,false]);
        assert.equal(topEdge.message,undefined);
        assert.equal(bottomEdge.message,undefined);
    });

    await t.test('a tall message needs both matching ends, including identity, text and height', () => {
        assert.deepEqual(messages(cases['both-edges'],'start',1), ['Oldest','Tall','Newest']);
        assert.deepEqual(messages(cases['changed-id'],'unverified',1), ['Newest']);
        assert.deepEqual(messages(cases['changed-text'],'unverified',1), ['Newest']);
        assert.deepEqual(messages(cases['one-edge'],'unverified',1), ['Newest']);
        assert.deepEqual(messages(cases['disjoint-edges'],'unverified',1), ['Newest']);
        assert.equal(cases['disjoint-edges'].value.history.unverifiedReason,'gap');
        assert.deepEqual(messages(cases['changed-height'],'start',1), ['Oldest','Newest']);
        assert.equal(cases['changed-height'].value.truncated, true);
    });

    await t.test('user input during gap recovery stops scrolling and a changed chat invalidates the result', () => {
        const row = cases['jump-input'];
        assert.deepEqual(messages(row,'interrupted',5), expectedMessages(260).slice(-27));
        assert.equal(row.value.history.restored, false);
        assert.equal(cases['jump-switch'].error, 'chat-changed');
        assert.equal(cases['jump-switch'].value, null);
        for (const stopped of [row,cases['jump-switch']]) {
            assert.equal(stopped.recovery.aborted, true);
            assert.equal(stopped.recovery.rewinds, 2);
            assert.equal(stopped.position, 1677+541-37, 'only one reverse tick should have been applied');
        }
    });

    await t.test('a screen of unsupported controls can bridge two pages without counting as messages', () => {
        const row = cases.bridge;
        assert.deepEqual(cases.videoAnchor, [{id:'4.6',kind:'mmui::ChatVideoItemView',top:240,bottom:276}]);
        assert.deepEqual(messages(row,'start',2), ['X','Y','A','B']);
        assert.equal(row.value.history.restored, true);
    });

    for (const variant of ['rebuilt','partial-rebuild']) {
        await t.test(variant+' uses two distinct text anchors and a consistent offset to reconnect clipped edges', () => {
            const row = cases[variant];
            assert.deepEqual(messages(row,'start',5), [
                'Older 1','Older 2','Older 3','Older 4','Previously clipped',
                'First anchor','Second anchor','Third','Fourth','Newest',
            ]);
            assert.equal(row.value.history.restored, true);
        });
    }

    for (const variant of ['repeat-only','image-only','single-text','direction-conflict','shift-conflict']) {
        await t.test(variant+' cannot establish an overlap after all control IDs change', () => {
            const row = cases[variant];
            const retained = messages(row,'unverified',5);
            assert.equal(retained.length, 5);
            assert.deepEqual(retained.slice(-3), ['Third','Fourth','Newest']);
            assert.equal(row.value.truncated, true);
        });
    }

    await t.test('a stalled scroll with the bottom bubble clipped cannot verify the latest messages', () => {
        const row = cases.cutBottom;
        assert.deepEqual(messages(row,'unverified',0), []);
        assert.equal(row.value.history.unverifiedReason, 'bottom');
        assert.equal(row.value.truncated, true);
        assert.equal(row.down, 1);
        assert.equal(row.up, 0);
    });

    for (const name of ['gap','recycled','blocked']) {
        await t.test(name+' does not admit unrelated rows or report complete history', () => {
            const row = cases[name];
            assert.deepEqual(messages(row,'unverified',4), ['A','B','C','D']);
            if (name === 'blocked') assert.equal(row.value.history.unverifiedReason, 'stationary');
            assert.equal(row.value.truncated, true);
            assert.equal(row.up, 1);
        });
    }

    await t.test('timeout retains verified history and attempts restoration', () => {
        const row = cases.timeout;
        assert.deepEqual(messages(row,'timeout',4), ['Y','Z','A','B','C','D']);
        assert.equal(row.value.truncated, true);
        assert.equal(row.value.history.restored, true);
        assert.equal(row.position, 0);
    });

    await t.test('user input retains verified pages and stops all further scrolling', () => {
        const row = cases.interrupted;
        assert.deepEqual(messages(row,'interrupted',4), ['Y','Z','A','B','C','D']);
        assert.equal(row.value.truncated, true);
        assert.equal(row.value.history.restored, false);
        assert.equal(row.up, 2);
        assert.equal(row.down, 0);
        assert.equal(row.position, 1);
    });

    await t.test('stale IDs and conversation switches invalidate the entire read', () => {
        for (const name of ['stale','changed','changed-after-restore']) {
            assert.equal(cases[name].error, 'chat-changed', name);
            assert.equal(cases[name].value, null, name);
        }
        assert.equal(cases.stale.up, 0);
        assert.equal(cases.changed.up, 2);
        assert.equal(cases.changed.down, 0);
        assert.equal(cases['changed-after-restore'].down, 1);
    });
});
