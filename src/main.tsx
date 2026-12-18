import { createRoot } from 'react-dom/client';
import { App } from './App';
import { SidebarWidthProvider } from './components/ResizableSidebar';
import './style.css';

createRoot(document.getElementById('root')!).render(<SidebarWidthProvider><App /></SidebarWidthProvider>);
