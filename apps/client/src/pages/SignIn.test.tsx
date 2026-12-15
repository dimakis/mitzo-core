import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useSession } from '../data/store';
import { SignIn, safeReturnPath } from './SignIn';

afterEach(() => {
  useSession.setState({ auth: { state: 'checking' }, signInRefusal: null, signingIn: false });
  vi.restoreAllMocks();
});

function renderAt(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route path="/sign-in" element={<SignIn />} />
        <Route path="/" element={<p>home</p>} />
        <Route path="/somewhere" element={<p>somewhere</p>} />
      </Routes>
    </MemoryRouter>,
  );
}

describe('sign-in', () => {
  it('shows a wrong passphrase in words and stays', async () => {
    useSession.setState({
      auth: { state: 'signed_out' },
      signIn: async () => {
        useSession.setState({ signInRefusal: { source: 'gateway', code: 'sign_in_refused' } });
        return false;
      },
    });
    renderAt('/sign-in');
    await userEvent.type(screen.getByLabelText('Passphrase'), 'not it');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('That passphrase is not right.');
  });

  it('says why the device was signed out', () => {
    useSession.setState({
      auth: { state: 'signed_out', reason: { source: 'gateway', code: 'login_expired' } },
    });
    renderAt('/sign-in');
    expect(screen.getByRole('alert')).toHaveTextContent('login has expired');
  });

  it('goes back where the owner was once signed in', async () => {
    const signIn = vi.fn(async () => {
      useSession.setState({ auth: { state: 'signed_in', device: 'iPhone', expiresAt: 1 } });
      return true;
    });
    useSession.setState({ auth: { state: 'signed_out' }, signIn });
    renderAt('/sign-in?returnTo=%2Fsomewhere');
    await userEvent.type(screen.getByLabelText('Passphrase'), 'the passphrase');
    await userEvent.clear(screen.getByLabelText('This device’s name'));
    await userEvent.type(screen.getByLabelText('This device’s name'), 'Phone');
    await userEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByText('somewhere')).toBeInTheDocument();
    expect(signIn).toHaveBeenCalledWith('the passphrase', 'Phone');
  });

  it('never returns to another site', () => {
    expect(safeReturnPath('//evil.example')).toBe('/');
    expect(safeReturnPath('https://evil.example')).toBe('/');
    expect(safeReturnPath('/\\evil.example')).toBe('/');
    expect(safeReturnPath(null)).toBe('/');
    expect(safeReturnPath('/chat/7')).toBe('/chat/7');
  });
});
