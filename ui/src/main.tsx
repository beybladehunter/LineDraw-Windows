import { render } from 'preact';
import { getIpc } from './ipc';

getIpc().then((ipc) => {
  render(<pre>{ipc.kind}</pre>, document.getElementById('app')!);
});
