import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { JOB_ACTIVE, JOB_NEEDS_LOGIN } from './labels';
import { app, bootError, dialog, init, login, prefs, ready, setPref } from './store';
import { Banners } from './components/Banners';
import { CampaignControls, CampaignTable } from './components/CampaignTable';
import { AddCampaignDialog, ArmDialog, LoginDialog, RemoveAccountDialog, SettingsDialog } from './components/Dialogs';
import { ArmManyDialog } from './components/ArmManyDialog';
import { DemoDialog } from './components/DemoDialog';
import { JobList } from './components/JobList';
import { LogPanel } from './components/LogPanel';
import { SettingsStrip } from './components/SettingsStrip';
import { Sidebar } from './components/Sidebar';
import { Toasts } from './components/Toasts';
import { Toolbar } from './components/Toolbar';
import { Segmented } from './ui';

const MIN_LOG = 150;
const MIN_WORK = 230;

function useWide(): boolean {
  const mq = typeof matchMedia !== 'undefined' ? matchMedia('(min-width: 1260px)') : null;
  const [wide, setWide] = useState(mq?.matches ?? false);
  useEffect(() => {
    if (!mq) return;
    const h = () => setWide(mq.matches);
    mq.addEventListener('change', h);
    return () => mq.removeEventListener('change', h);
  }, []);
  return wide;
}

function Main({ wide }: { wide: boolean }) {
  const s = app.value!;
  const tab = prefs.tab.value;
  const activeJobs = s.jobs.filter((j) => JOB_ACTIVE.includes(j.state)).length;
  const attn = s.jobs.some((j) => JOB_NEEDS_LOGIN.includes(j.state) && JOB_ACTIVE.includes(j.state));
  return (
    <main class={`main${wide ? ' is-wide' : ''}`}>
      <SettingsStrip />
      {wide ? (
        <div class="main-cols">
          <section class="col col-camp" aria-label="活動清單">
            <div class="pane-head pane-head-wrap">
              <h2>
                活動清單 <span class="count">{s.campaigns.length}</span>
              </h2>
              <CampaignControls />
            </div>
            <CampaignTable />
          </section>
          <section class="col col-jobs" aria-label="排程任務">
            <JobList />
          </section>
        </div>
      ) : (
        <>
          <div class="tabbar">
            <Segmented
              value={tab}
              label="主要內容"
              class="seg-tabs"
              options={[
                { id: 'campaigns', label: `活動清單 ${s.campaigns.length}` },
                {
                  id: 'jobs',
                  label: `排程任務 ${s.jobs.length}`,
                  badge: attn ? <i class="attn-dot" title="有任務需要重新登入" /> : activeJobs > 0 ? <i class="run-dot" title="有任務進行中" /> : null,
                },
              ]}
              onChange={(v) => setPref('tab', v)}
            />
            {tab === 'campaigns' && (
              <div class="tabtools">
                <CampaignControls />
              </div>
            )}
          </div>
          <div class="tabbody">{tab === 'campaigns' ? <CampaignTable /> : <JobList showHead={false} />}</div>
        </>
      )}
    </main>
  );
}

function Splitter({ height, onChange }: { height: number; onChange: (h: number) => void }) {
  const drag = useRef<{ y: number; h: number } | null>(null);
  const clamp = (h: number) => Math.max(MIN_LOG, Math.min(h, window.innerHeight - 48 - MIN_WORK));
  return (
    <div
      class="splitter"
      role="separator"
      aria-orientation="horizontal"
      aria-label="調整記錄面板高度（上下方向鍵）"
      aria-valuenow={Math.round(height)}
      aria-valuemin={MIN_LOG}
      tabIndex={0}
      onPointerDown={(e) => {
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        drag.current = { y: e.clientY, h: height };
      }}
      onPointerMove={(e) => {
        if (drag.current) onChange(clamp(drag.current.h + (drag.current.y - e.clientY)));
      }}
      onPointerUp={() => (drag.current = null)}
      onDblClick={() => onChange(clamp(height < 330 ? 360 : 240))}
      onKeyDown={(e) => {
        if (e.key === 'ArrowUp') {
          e.preventDefault();
          onChange(clamp(height + 24));
        } else if (e.key === 'ArrowDown') {
          e.preventDefault();
          onChange(clamp(height - 24));
        }
      }}
    >
      <i />
    </div>
  );
}

function Dialogs() {
  const d = dialog.value;
  return (
    <>
      {d?.kind === 'arm' && <ArmDialog key={d.campaignKey ?? 'none'} campaignKey={d.campaignKey} />}
      {d?.kind === 'armMany' && <ArmManyDialog key={d.campaignKeys.join(',')} keys={d.campaignKeys} />}
      {d?.kind === 'addCampaign' && <AddCampaignDialog />}
      {d?.kind === 'settings' && <SettingsDialog />}
      {d?.kind === 'removeAccount' && <RemoveAccountDialog accountId={d.accountId} />}
      {d?.kind === 'demo' && <DemoDialog />}
      {login.value && <LoginDialog />}
    </>
  );
}

export function App() {
  useEffect(() => {
    void init();
  }, []);
  const wide = useWide();
  const [vh, setVh] = useState(window.innerHeight);
  useLayoutEffect(() => {
    const h = () => setVh(window.innerHeight);
    window.addEventListener('resize', h);
    return () => window.removeEventListener('resize', h);
  }, []);

  if (bootError.value) {
    return (
      <div class="boot boot-error" role="alert">
        <h1>無法啟動</h1>
        <p>{bootError.value}</p>
        <p class="muted">核心沒有回應。請關閉後重新開啟 LineDraw；如果持續發生，請匯出 %APPDATA%\LineDraw\logs 內的記錄。</p>
        <button type="button" class="btn btn-primary btn-md" onClick={() => location.reload()}>
          <span>重新載入</span>
        </button>
      </div>
    );
  }
  if (!ready.value || !app.value) return <div class="boot" role="status">載入中…</div>;

  const defaultH = vh >= 800 ? 300 : 232;
  const logH = Math.max(MIN_LOG, Math.min(prefs.logHeight.value || defaultH, vh - 48 - MIN_WORK));

  return (
    <div class="shell" style={{ '--log-h': `${logH}px` } as never}>
      <Toolbar />
      <Banners />
      <div class="workspace">
        <Sidebar />
        <Main wide={wide} />
      </div>
      <Splitter height={logH} onChange={(h) => setPref('logHeight', h)} />
      <LogPanel />
      <Toasts />
      <Dialogs />
    </div>
  );
}
