/** Vite includes repo-local feature styles in the initial UI bundle, without a central CSS list. */
import.meta.glob('./*/style.css', { eager: true });
