const root = document.getElementById('root')
const route = location.pathname
root.textContent = `A web app built into the binary, at ${route}.`
fetch('/api/health')
    .then((answer) => answer.text())
    .then((health) => root.append(` The API says: ${health}.`))
