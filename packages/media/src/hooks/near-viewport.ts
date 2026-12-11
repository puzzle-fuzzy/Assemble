/** 观察真实内容滚动区；窗口滚动与桌面固定侧栏使用同一套按需加载。 */
export function observeNearViewport(
  element: Element,
  onVisible: () => void,
  margin = "400px 0px",
) {
  if (typeof IntersectionObserver === "undefined") return null;
  const observer = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) onVisible();
    },
    {
      root: element.closest(
        "[data-radix-scroll-area-viewport], [data-slot='scroll-area-viewport']",
      ),
      rootMargin: margin,
    },
  );
  observer.observe(element);
  return () => observer.disconnect();
}
